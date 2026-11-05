use super::*;
struct EmptyAssets;
impl EventAssets for EmptyAssets {}

fn fixture() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1, 100, None, 0)? else {
        panic!("actor creation");
    };
    world.actors.get_mut(id).unwrap().anim.set_data_attached();
    Ok((world, id))
}

#[test]
fn manager_clone_after_animator_unlink_still_detaches_all_local_slots() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    let CreateOutcome::Created(source) = world.actors.create(2, 0, None, 0)? else {
        panic!("source");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.clone_of = Some(source);
    actor.animation.clone_source = None;
    actor.set_animation_slot(3, 0x123);
    actor.animation.loaded_sources[3] = Some(std::sync::Arc::from([0u8; 16]));
    world.detach_animation_slots_with_scripts(&mut EmptyAssets, None, id, 1)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        actor.animation_slot(3),
        None,
        "manager clone arm passes all slots"
    );
    assert_eq!(
        actor.clone_of,
        Some(source),
        "local detach preserves model clone marker"
    );
    Ok(())
}

#[test]
fn detaching_a_running_cached_sub_jumps_to_zero_in_mode0_cleanup() -> io::Result<()> {
    use crate::{
        animation_precreate::{PrecreatedRowState, PrecreatedSourceTable},
        complement::SubAnimationData,
    };
    let (mut world, id) = fixture()?;
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&4u32.to_le_bytes());
    for _ in 0..4 {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let source: std::sync::Arc<[u8]> = bytes.into();
    let mut table = PrecreatedSourceTable::new(source.clone())?;
    table.acquire(1, |_, _, _| Ok(true))?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(3, 0x123);
    actor.animation.loaded_sources[3] = Some(source);
    actor.animation.precreated_sources[3] = Some(table);
    actor.animation.sub.set(
        SubAnimationData {
            slot: 3,
            index: 1,
            ..Default::default()
        },
        20.0,
        true,
    )?;
    // DetachData 28E82C frees the row the sub ran; 28E848's mode0 loop then
    // calls DeleteThis through the freed row.
    let error = world
        .detach_animation_slots_with_scripts(&mut EmptyAssets, None, id, 1 << 3)
        .unwrap_err();
    assert!(error.to_string().contains("AM05"), "{error}");
    assert!(error.to_string().contains("address 0"), "{error}");
    let actor = world.actors.get(id).unwrap();
    assert!(actor.animation.sub.running().is_none());
    assert_eq!(
        actor.animation.precreated_row_state(3, 1),
        Some(PrecreatedRowState::Deleted)
    );
    assert!(actor.animation.loaded_sources[3].is_some());
    Ok(())
}
