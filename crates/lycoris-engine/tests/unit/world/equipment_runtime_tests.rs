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
fn live_model_detach_uses_personal_selection_or_full_packed_identity() -> io::Result<()> {
    for packed in [0, 100] {
        let (mut world, mut source, parent, mut interpreter) = setup(packed)?;
        world.display_equipment_owned_with_scripts(
            &mut source,
            Some(&mut interpreter),
            parent,
            &[1, 2],
            1,
            1,
        )?;
        world.equipment_character_detached_with_scripts(
            &mut source,
            Some(&mut interpreter),
            parent,
            0x200,
        )?;
        assert_eq!(
            children(&world, parent).len(),
            3,
            "slot7-only detach leaves equipment"
        );
        world.equipment_character_detached_with_scripts(
            &mut source,
            Some(&mut interpreter),
            parent,
            1,
        )?;
        let list = world
            .equipment_lists
            .get(usize::from(parent.index))
            .unwrap();
        if packed == 0 {
            assert_eq!(
                list.elements().iter().map(|e| e.item).collect::<Vec<_>>(),
                [2]
            );
            counts(&world, 3003, 2);
        } else {
            assert!(list.elements().is_empty());
            counts(&world, 3003, 0);
        }
        for number in [3001, 3002] {
            counts(&world, number, 0);
        }
    }
    Ok(())
}
#[test]
fn live_external_child_delete_broadcast_parent_release_and_slot_reuse() -> io::Result<()> {
    let (mut world, mut source, parent, mut interpreter) = setup(100)?;
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        1,
    )?;
    let old = children(&world, parent);
    assert!(world.remove_actor_with_scripts(&mut source, Some(&mut interpreter), old[0])?);
    let list = world
        .equipment_lists
        .get(usize::from(parent.index))
        .unwrap();
    assert!(list.elements()[0].models[0].character.is_none());
    assert_eq!(list.elements()[0].models[1].character, Some(old[1]));
    counts(&world, 3001, 1);
    counts(&world, 3002, 2);
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        1,
    )?;
    let active = children(&world, parent);
    assert_eq!(active.len(), 2);
    assert!(world.remove_actor_with_scripts(&mut source, Some(&mut interpreter), parent)?);
    assert!(
        world
            .equipment_lists
            .get(usize::from(parent.index))
            .is_none()
    );
    for child in active {
        assert!(world.actors.get(child).is_none());
    }
    for number in [3001, 3002] {
        counts(&world, number, 0);
    }
    let CreateOutcome::Created(reused) = world.actors.create(1, 100, None, 0)? else {
        panic!("reused")
    };
    assert_eq!(reused.index, parent.index);
    assert_ne!(reused.generation, parent.generation);
    world.equipment_character_created(reused)?;
    assert!(
        world
            .equipment_lists
            .get(usize::from(reused.index))
            .unwrap()
            .elements()
            .is_empty()
    );
    Ok(())
}
#[test]
fn live_nonzero_fade_refuses_and_failed_partial_state_restores() -> io::Result<()> {
    let (mut world, mut source, parent, mut interpreter) = setup(100)?;
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        1,
    )?;
    // Model attachment creates the native AutoRate owner. This synthetic
    // provider deliberately cannot qualify its destinations; a bare child
    // would correctly select immediate deletion instead of this error path.
    for child in children(&world, parent) {
        world.actors.get_mut(child).unwrap().data_attached = true;
        world.equipment_fade_attach(&mut source, child)?;
    }
    world.equipment_lists.delete_fade_bits = 2.0f32.to_bits();
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("equipment fade".into());
    let error = world
        .display_equipment_owned_with_scripts(
            &mut source,
            Some(&mut interpreter),
            parent,
            &[1],
            1,
            2,
        )
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    let list = world
        .equipment_lists
        .get(usize::from(parent.index))
        .unwrap();
    assert!(list.failed());
    assert!(list.elements()[0].models[0].character.is_none());
    for number in [3001, 3002] {
        counts(&world, number, 2);
    }
    assert!(
        world
            .display_equipment_owned_with_scripts(
                &mut source,
                Some(&mut interpreter),
                parent,
                &[1],
                1,
                1
            )
            .is_err(),
        "partial failure is terminal"
    );
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("equipment fade".into()), digest);
    assert!(
        !world
            .equipment_lists
            .get(usize::from(parent.index))
            .unwrap()
            .failed()
    );
    assert_eq!(children(&world, parent).len(), 2);
    Ok(())
}

#[test]
fn live_parent_run_precedes_child_loadcheck_and_explicit_callback_bypasses_admission()
-> io::Result<()> {
    let (mut world, mut source, parent, mut interpreter) = setup(100)?;
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        1,
    )?;
    let child_ids = children(&world, parent);
    assert_eq!(child_ids.len(), 2);
    world.actors.get_mut(parent).unwrap().data_attached = true;
    assert!(child_ids.iter().all(|id| id.index > parent.index));

    // A cancelled/missing shared file is a real LoadCheck completion branch
    // (USA280728/280830), not an artificial ready byte copied from a save.
    // Keep the actor pending masks so each child's own later turn must clear
    // them. Element+child reference ownership is otherwise unchanged.
    for number in [3001, 3002] {
        world.model_resources.release_model(
            Key {
                character: number,
                selector: 1,
            },
            2,
        );
        world.model_resources.release_animation(
            Key {
                character: number,
                selector: 0x1801,
            },
            2,
        );
    }
    assert!(
        child_ids
            .iter()
            .all(|id| world.actors.get(*id).unwrap().shared_model_load.unwrap() & 0x3ff != 0)
    );

    world.equipment_loadcheck_stage_with_scripts(&mut source, Some(&mut interpreter))?;
    assert_eq!(children(&world, parent), child_ids);
    assert!(
        child_ids
            .iter()
            .all(|id| world.actors.get(*id).unwrap().shared_model_load == Some(0))
    );
    assert!(
        world
            .equipment_lists
            .get(usize::from(parent.index))
            .unwrap()
            .elements()[0]
            .models
            .iter()
            .all(|slot| slot.flags & 12 == 4)
    );

    // Normal50002800 Run is now denied. Pending-free child readiness does
    // not override the parent's handler/no-render/halt admission mask.
    let actor = world.actors.get_mut(parent).unwrap();
    actor.data_attached = false;
    actor.render.no_render = true;
    actor.halt_mask = 8;
    world.equipment_loadcheck_stage_with_scripts(&mut source, Some(&mut interpreter))?;
    assert_eq!(children(&world, parent), child_ids);

    world.equipment_character_attached_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        1,
    )?;
    assert!(children(&world, parent).is_empty());
    assert!(child_ids.iter().all(|id| world.actors.get(*id).is_none()));
    assert!(
        world
            .equipment_lists
            .get(usize::from(parent.index))
            .unwrap()
            .elements()[0]
            .models
            .iter()
            .all(|slot| slot.flags & 15 == 10)
    );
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

#[test]
fn live_empty_life_controller_deletes_current_owner_and_continues_dispatch() -> io::Result<()> {
    let (mut world, mut source, parent, mut interpreter) = setup(100)?;
    world.display_equipment_owned_with_scripts(
        &mut source,
        Some(&mut interpreter),
        parent,
        &[1],
        1,
        1,
    )?;
    let equipment = children(&world, parent);
    let CreateOutcome::Created(later) = world.actors.create(3003, 0, None, 0)? else {
        panic!("later")
    };
    // Missing model status clears this later actor's pending bit only when
    // the manager successfully advances past the deleted current owner.
    world.actors.get_mut(later).unwrap().shared_model_load = Some(1);
    world.actors.get_mut(parent).unwrap().data_attached = true;
    world.equipment_fades.life.ensure(parent)?;
    world.equipment_loadcheck_stage_with_scripts(&mut source, Some(&mut interpreter))?;
    assert!(world.actors.get(parent).is_none());
    assert!(equipment.iter().all(|id| world.actors.get(*id).is_none()));
    assert!(
        world
            .equipment_lists
            .get(usize::from(parent.index))
            .is_none()
    );
    assert!(world.equipment_fades.life.get(parent).is_none());
    for number in [3001, 3002] {
        counts(&world, number, 0);
    }
    assert_eq!(world.actors.get(later).unwrap().shared_model_load, Some(0));
    assert!(
        !world.actors.manager_run_active(),
        "native life stop is successful dispatch, not a failure latch"
    );
    Ok(())
}
