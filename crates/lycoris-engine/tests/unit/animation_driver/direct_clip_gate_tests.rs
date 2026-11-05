use super::*;
use crate::world::{PlaybackPolicy, World};
use lycoris_core::GameBuild;

const EVENT_SET: u32 = (5 << 10) | 1;

/// A word-table set holding only Kods member 2 (animation 1), like Jack's
/// `1207#5.1` in event 600/2's slot 3: member 4 is the sentinel and member 6
/// lies past the count.
fn member_two_set() -> std::sync::Arc<[u8]> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&5u32.to_le_bytes());
    for offset in [u32::MAX, u32::MAX, 0, u32::MAX, u32::MAX] {
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    bytes.into()
}

fn slot_three_actor() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(3, EVENT_SET);
    actor.data_attached = true;
    actor.anim.set_data_attached();
    Ok((world, id))
}

fn direct(index: u32, slot: u8, behaviour: u16) -> AnimationRequest {
    AnimationRequest {
        index,
        slot,
        behaviour,
        ..Default::default()
    }
}

type RingState = ((usize, usize), Option<AnimationRequest>, u8, u32, u8);

fn ring_state(world: &World, id: ActorId) -> RingState {
    let actor = world.actors.get(id).unwrap();
    (
        actor.anim.cursors(),
        actor.anim.next_parked(),
        actor.anim.flags(),
        actor.animation.direct_motion_count,
        actor.animation.motion_status,
    )
}

#[test]
fn get_kods_address_answers_minus_one_only_where_the_console_does() {
    let table = |control: u32, entries: &[u8]| {
        let mut bytes = b"Kods".to_vec();
        bytes.extend_from_slice(&control.to_le_bytes());
        bytes.extend_from_slice(entries);
        bytes
    };
    let halfwords = table((1 << 20) | 3, &[0, 0, 0xff, 0xff, 4, 0]);
    assert!(!kods_member_absent(&halfwords, 0));
    assert!(kods_member_absent(&halfwords, 1));
    assert!(!kods_member_absent(&halfwords, 2));
    assert!(kods_member_absent(&halfwords, 3));
    let absolute = table(0x8000_0002, &[0x10, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
    assert!(!kods_member_absent(&absolute, 0));
    assert!(kods_member_absent(&absolute, 1));
    // Widths 2 and 3 answer the table pointer (304E2C..304E38).
    assert!(!kods_member_absent(&table((2 << 20) | 1, &[]), 0));
    assert!(kods_member_absent(&table(0, &[]), 0));
    assert!(kods_member_absent(b"Sdok\x01\0\0\0\0\0\0\0", 0));
}

#[test]
fn an_absent_member_is_refused_before_the_replace_clear() -> io::Result<()> {
    for precreated in [false, true] {
        let (mut world, id) = slot_three_actor()?;
        let set = member_two_set();
        let actor = world.actors.get_mut(id).unwrap();
        if precreated {
            let table = crate::animation_precreate::PrecreatedSourceTable::new(set)?;
            actor.animation.precreated_sources[3] = Some(table);
        } else {
            actor.animation.loaded_sources[3] = Some(set);
        }
        let file = actor.file.unwrap();
        // A queued block the replace-clear at 28E160..28E1B4 would delete.
        assert!(
            world
                .animation
                .park_direct(&mut world.actors, id, direct(1, 3, 0))
        );
        let before = ring_state(&world, id);
        for index in [2, 3] {
            assert!(!world.animation.park_direct(
                &mut world.actors,
                id,
                direct(index, 3, behaviour::REPLACE)
            ));
            assert_eq!(ring_state(&world, id), before);
            let refused = AnimationDiagnostic::ClipRefusedAbsent {
                actor: id,
                address: ClipAddress {
                    disk: file.disk,
                    set: EVENT_SET,
                    index,
                    slot: 3,
                },
            };
            assert!(world.animation.diagnostics().contains(&refused));
        }
        // The member the set holds still replaces the queue.
        assert!(world.animation.park_direct(
            &mut world.actors,
            id,
            direct(1, 3, behaviour::REPLACE)
        ));
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.anim.parked(), 1);
        assert_ne!(
            actor.anim.flags() & crate::complement::running_flags::RING_CLEARED,
            0
        );
        assert_eq!(actor.animation.direct_motion_count, 1);
    }
    Ok(())
}

#[test]
fn a_null_set_pointer_and_slot_eight_are_refused() -> io::Result<()> {
    let (mut world, id) = slot_three_actor()?;
    let before = ring_state(&world, id);
    for slot in [2, 8] {
        assert!(!world.animation.park_direct(
            &mut world.actors,
            id,
            direct(1, slot, behaviour::REPLACE)
        ));
        assert_eq!(ring_state(&world, id), before);
    }
    let unset = AnimationDiagnostic::SlotUnset {
        actor: id,
        slot: 2,
        index: 1,
    };
    assert!(world.animation.diagnostics().contains(&unset));
    Ok(())
}

#[test]
fn a_set_still_loading_parks_and_its_switch_decides() -> io::Result<()> {
    let (mut world, id) = slot_three_actor()?;
    assert!(
        world
            .animation
            .park_direct(&mut world.actors, id, direct(2, 3, behaviour::REPLACE))
    );
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.anim.next_parked().map(|block| block.index), Some(2));
    assert_eq!(
        (
            actor.animation.direct_motion_count,
            actor.animation.motion_status
        ),
        (1, 2)
    );
    Ok(())
}
