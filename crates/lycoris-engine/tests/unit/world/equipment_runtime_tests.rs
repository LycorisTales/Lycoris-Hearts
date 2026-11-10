//! Live ownership checks; synthetic source spans exercise pending counted files.
use super::*;
use crate::{
    checkpoint::WorldState,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    inventory::ItemInfo,
    model_resources::Key,
};

struct Source;
impl EventAssets for Source {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        character: u16,
        kind: u8,
        _: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        Ok(
            matches!(kind, 0 | 6).then_some(crate::character_files::SourceSpan {
                disk: u32::from(character),
                offset: 0,
                length: 64,
            }),
        )
    }
}
fn setup(packed: u32) -> io::Result<(World, Source, ActorId, crate::interpreter::Interpreter)> {
    let mut raw = vec![0; ITEM_PARAMETER_BYTES];
    for (item, models) in [(1usize, [3001u16, 3002u16]), (2, [3003, 0])] {
        let row = &mut raw[item * 28..(item + 1) * 28];
        row[0..2].copy_from_slice(&models[0].to_le_bytes());
        row[2..4].copy_from_slice(&models[1].to_le_bytes());
        row[0x14] = 0x10;
    }
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "equipment lifecycle synthetic".into(),
        raw.into(),
    )?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    let CreateOutcome::Created(parent) = world.actors.create(1, packed, None, 0)? else {
        panic!("parent")
    };
    world.equipment_character_created(parent)?;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .inventory
        .second[0] = ItemInfo([1, 0, 1, 1]);
    Ok((
        world,
        Source,
        parent,
        crate::interpreter::Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(1),
        ),
    ))
}
fn counts(world: &World, number: u16, expected: u32) {
    let model = world.model_resources.model(Key {
        character: number,
        selector: 1,
    });
    let animation = world.model_resources.animation(Key {
        character: number,
        selector: 0x1801,
    });
    if expected == 0 {
        assert!(model.is_none());
        assert!(animation.is_none());
    } else {
        assert_eq!(model.unwrap().references, expected);
        assert_eq!(animation.unwrap().references, expected);
    }
}
fn children(world: &World, parent: ActorId) -> Vec<ActorId> {
    world
        .equipment_lists
        .get(usize::from(parent.index))
        .unwrap()
        .elements()
        .iter()
        .flat_map(|e| e.models.iter().filter_map(|s| s.character))
        .collect()
}
#[test]
fn live_two_model_counts_hide_recreate_destroy_and_restore() -> io::Result<()> {
    let (mut world, mut source, parent, mut interpreter) = setup(100)?;
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        1,
    )?;
    let first = children(&world, parent);
    assert_eq!(first.len(), 2);
    for number in [3001, 3002] {
        counts(&world, number, 2);
    }
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("equipment live".into());
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        2,
    )?;
    assert!(children(&world, parent).is_empty());
    for child in &first {
        assert!(world.actors.get(*child).is_none());
    }
    for number in [3001, 3002] {
        counts(&world, number, 1);
    }
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        1,
    )?;
    let second = children(&world, parent);
    assert_eq!(second.len(), 2);
    assert!(
        second.iter().all(|id| !first.contains(id)),
        "slot generation changes on recreation"
    );
    for number in [3001, 3002] {
        counts(&world, number, 2);
    }
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        0,
    )?;
    assert!(
        world
            .equipment_lists
            .get(usize::from(parent.index))
            .unwrap()
            .elements()
            .is_empty()
    );
    for number in [3001, 3002] {
        counts(&world, number, 0);
    }
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("equipment live".into()), digest);
    assert_eq!(children(&world, parent), first);
    for number in [3001, 3002] {
        counts(&world, number, 2);
    }
    Ok(())
}

#[test]
fn live_equipment_creation_callbacks_update_active_slot_list_and_checkpoint() -> io::Result<()> {
    let (mut world, mut source, parent, mut interpreter) = setup(100)?;
    let CreateOutcome::Created(hole) = world.actors.create(500, 0, None, 0)? else {
        panic!("hole")
    };
    world.equipment_character_created(hole)?;
    let CreateOutcome::Created(later) = world.actors.create(501, 0, None, 0)? else {
        panic!("later")
    };
    world.equipment_character_created(later)?;
    world.remove_actor_with_scripts(&mut source, Some(&mut interpreter), hole)?;
    world.actors.begin_manager_run()?;
    assert_eq!(world.actors.next_manager_actor()?, Some(parent));

    // Invoke real World equipment model/character callbacks while the manager
    // list is active. This does not claim LoadCheck currently executes scripts.
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        1,
    )?;
    let created = children(&world, parent);
    assert_eq!(created.len(), 2);
    assert_eq!(created[0].index, hole.index);
    assert_ne!(created[0].generation, hole.generation);
    assert!(created[1].index > later.index);
    for number in [3001, 3002] {
        counts(&world, number, 2);
    }
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("active equipment callback creation".into());

    for pass in 0..2 {
        if pass != 0 {
            saved.restore(&mut world)?;
            assert_eq!(
                world.seeded_digest("active equipment callback creation".into()),
                digest
            );
        }
        let mut visited = Vec::new();
        while let Some(id) = world.actors.next_manager_actor()? {
            visited.push(id);
            world.shared_model_load_check_actor_with_scripts(
                &mut source,
                Some(&mut interpreter),
                id,
            )?;
        }
        // Original empty-slot pointers remain nonnull. With no deletion-made
        // null entry, creation appends another pointer to the same live slot.
        assert_eq!(visited, [created[0], later, created[0], created[1]]);
        assert!(
            created
                .iter()
                .all(|id| world.actors.get(*id).unwrap().shared_model_load.unwrap() & 1 != 0)
        );
        for number in [3001, 3002] {
            counts(&world, number, 2);
        }
        world.actors.finish_manager_run();
        assert!(!world.actors.manager_run_active());
    }
    Ok(())
}

fn person_seven(world: &mut World) -> &mut crate::personal::PersonalData {
    let seed = world.session_seed.as_mut().unwrap();
    seed.state.people.get_mut(7).unwrap()
}

/// Command_1a with item 0 (2CB618..2CB640): SearchItemInfo finds no index,
/// and ReflectArmorModelingType 2967DC..2968D4 writes record 0's model byte
/// only behind CharaParaCode_023's equipped-armor answer (288710).
#[test]
fn command_1a_item_zero_reflects_record_zero_behind_the_equipped_armor_gate() -> io::Result<()> {
    let mut raw = vec![0; ITEM_PARAMETER_BYTES];
    // Record 0: kind 2 (+0x14 high nibble) and model word 0x0105.
    raw[0..2].copy_from_slice(&0x0105u16.to_le_bytes());
    raw[0x14] = 0x20;
    // Item 2 is an armor (kind 2), item 3 a weapon (kind 1).
    raw[2 * 28 + 0x14] = 0x20;
    raw[3 * 28 + 0x14] = 0x10;
    let seed = SessionSeed::blank(GameBuild::Usa, "command 1a item zero".into(), raw.into())?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    let request = EquipmentRequest {
        character: 7,
        variant: 0,
        item: 0,
        update_inventory_equipment: true,
        equipment_flags: 0,
        display_type: 0,
        display_operation: 0,
    };
    person_seven(&mut world).set_armor_model(9);
    // 2887FC..288808: an equipped weapon is passed over; the getter is 0.
    person_seven(&mut world).inventory.second[0] = ItemInfo([3, 0, 1, 1]);
    world.apply_equipment(&mut Source, request)?;
    assert_eq!(person_seven(&mut world).armor_model(), 9);
    // 2887C8..2887D0: so is an armor whose +3 bit 0 is clear.
    person_seven(&mut world).inventory.second[1] = ItemInfo([2, 0, 1, 0]);
    world.apply_equipment(&mut Source, request)?;
    assert_eq!(person_seven(&mut world).armor_model(), 9);
    // Equipped, it opens the gate, and 296820 reads record 0 (s3 is still
    // the item operand): 296848 loads 0x0105 and 2968D4 stores its low byte.
    person_seven(&mut world).inventory.second[1] = ItemInfo([2, 0, 1, 1]);
    world.apply_equipment(&mut Source, request)?;
    assert_eq!(person_seven(&mut world).armor_model(), 5);
    // 2CB624: no index, so no entry's equipped bit changed.
    let entries = person_seven(&mut world).inventory.second;
    assert_eq!((entries[0].0, entries[1].0), ([3, 0, 1, 1], [2, 0, 1, 1]));
    Ok(())
}
