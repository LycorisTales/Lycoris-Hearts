use super::*;
use crate::{
    actors::ActorId,
    checkpoint::WorldState,
    world::{PlaybackPolicy, World},
};
#[test]
fn equipment_borrow_snapshot_digest_distinguishes_absence() -> io::Result<()> {
    let mut slots = EquipmentSlots::<ActorId>::default();
    let digest = |slots: &EquipmentSlots<ActorId>| {
        let mut bytes = Vec::new();
        slots.fold_digest(&mut |part| bytes.extend_from_slice(part));
        bytes
    };
    let absent = digest(&slots);
    slots.character_created(0, 1)?;
    let list = slots.take(0)?.unwrap();
    let interrupted = slots.clone();
    assert_ne!(digest(&interrupted), absent);
    assert!(interrupted.require_available(0).is_err());
    assert_eq!(
        interrupted.retained_bytes(),
        0,
        "borrow flags are inline state"
    );
    slots.put(0, list);
    assert!(slots.require_available(0).is_ok());
    Ok(())
}

#[test]
fn equipment_world_checkpoint_retains_two_slots_pending_failure_and_generations() -> io::Result<()>
{
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let pristine = world.seeded_digest("equipment-checkpoint".into());
    world.equipment_lists.character_created(195, 1)?;
    assert_ne!(world.seeded_digest("equipment-checkpoint".into()), pristine);
    let list = world.equipment_lists.get_mut(195).unwrap();
    let mut e = EquipmentElement {
        item: 210,
        category: 1,
        attachment_code: 12,
        ..Default::default()
    };
    e.models[0] = crate::equipment_element::EquipmentModelSlot {
        number: 3042,
        flags: 9,
        character: Some(ActorId {
            index: 7,
            generation: 3,
        }),
    };
    e.models[1] = crate::equipment_element::EquipmentModelSlot {
        number: 3043,
        flags: 4,
        character: Some(ActorId {
            index: 8,
            generation: 9,
        }),
    };
    list.elements.push(e.clone());
    list.pending = Some(e);
    list.failed = true;
    let snapshot = WorldState::capture(&world);
    let digest = world.seeded_digest("equipment-checkpoint".into());
    assert!(snapshot.retained_bytes() >= world.equipment_lists.retained_bytes());
    assert_eq!(
        snapshot.equipment_lists.retained_bytes(),
        std::mem::size_of::<EquipmentElement<ActorId>>()
    );
    world
        .equipment_lists
        .get_mut(195)
        .unwrap()
        .pending
        .as_mut()
        .unwrap()
        .models[1]
        .character
        .as_mut()
        .unwrap()
        .generation += 1;
    assert_ne!(world.seeded_digest("equipment-checkpoint".into()), digest);
    snapshot.restore(&mut world)?;
    assert_eq!(world.equipment_lists, snapshot.equipment_lists);
    assert_eq!(world.seeded_digest("equipment-checkpoint".into()), digest);
    world.equipment_lists.release_external(&ActorId {
        index: 7,
        generation: 3,
    });
    assert_ne!(world.seeded_digest("equipment-checkpoint".into()), digest);
    snapshot.restore(&mut world)?;
    assert_eq!(world.equipment_lists, snapshot.equipment_lists);
    assert_eq!(world.seeded_digest("equipment-checkpoint".into()), digest);
    Ok(())
}
