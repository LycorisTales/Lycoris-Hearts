use super::super::{GameBuild, PlaybackPolicy};
use super::*;
use crate::{actors::CreateOutcome, equipment_element::EquipmentElement};

fn create(world: &mut World, number: u32, packed: u32) -> crate::actors::ActorId {
    match world.actors.create(number, packed, None, 0).unwrap() {
        CreateOutcome::Created(id) => id,
        _ => panic!("fixture must create fresh actor"),
    }
}

#[test]
fn equipment_reference_world_preserves_slot_holes_primary_and_generation() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let hole = create(&mut world, 2, 0);
    let parent = create(&mut world, 1, 7);
    let fallback = create(&mut world, 3001, 0x10700102);
    let primary = create(&mut world, 3099, 9);
    world.actors.remove(hole);
    world
        .equipment_lists
        .character_created(parent.index as usize, 1)?;
    let mut element = EquipmentElement {
        category: 1,
        ..Default::default()
    };
    element.models[0].character = Some(primary);
    element.models[1].character = Some(fallback);
    world
        .equipment_lists
        .get_mut(parent.index as usize)
        .unwrap()
        .elements_mut()
        .push(element);
    assert_eq!(world.equipment_reference(9950, (1, 7))?, (3099, 9));
    world
        .equipment_lists
        .get_mut(parent.index as usize)
        .unwrap()
        .elements_mut()[0]
        .models[0]
        .character = None;
    assert_eq!(world.equipment_reference(9950, (1, 7))?, (3001, 2));
    assert_eq!(world.equipment_reference(9951, (1, 7))?, (0, 0));
    assert_eq!(world.equipment_reference(9950, (1, 8))?, (0, 0));
    world
        .equipment_lists
        .get_mut(parent.index as usize)
        .unwrap()
        .elements_mut()[0]
        .models[0]
        .character = Some(primary);
    world.actors.remove(primary);
    assert!(world.equipment_reference(9950, (1, 7)).is_err());
    Ok(())
}
