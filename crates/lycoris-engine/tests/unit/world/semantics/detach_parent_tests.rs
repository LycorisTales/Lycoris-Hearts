use super::*;
use crate::{
    actors::CreateOutcome,
    commands::{actor_semantics::ActorRef, request::RequestOrigin},
    placement::{AttachedTransform, Attachment, Placement, Posture, Vector3},
    world::{NoAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;

/// A stick held in a hand: hand-relative local, world beside its holder.
fn held_stick() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(holder) = world.actors.create(8, 0, None, 0)? else {
        panic!("holder allocation failed");
    };
    let CreateOutcome::Created(stick) = world.actors.create(2211, 0, None, 0)? else {
        panic!("stick allocation failed");
    };
    let local = Placement {
        position: Vector3::new(1.0, 2.0, 3.0),
        posture: Posture {
            pitch: 0.0,
            yaw: 0.5,
            roll: 0.0,
        },
    };
    let world_placement = Placement {
        position: Vector3::new(8219.0, -1381.0, 125.0),
        posture: Posture::from_yaw(1.3),
    };
    let entry = world.actors.get_mut(stick).unwrap();
    entry.data_attached = true;
    entry.placement = world_placement;
    entry.attachment = Some(Attachment::CharacterBone {
        parent: holder,
        bone: [0; 16],
        transform: AttachedTransform {
            local,
            world: world_placement,
            resolved: true,
            local_written: false,
            keep_world: false,
        },
    });
    Ok((world, stick))
}

fn detach(world: &mut World, stick: ActorId, flags: u32) -> io::Result<()> {
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 2,
        script: 1,
    };
    let actor = ActorRef {
        index: stick.index,
        number: 2211,
        variant: 0,
    };
    world.apply_call(
        &mut NoAssets,
        origin,
        0x27,
        Call::DetachParent { actor, flags },
        &mut None,
        None,
    )?;
    Ok(())
}

#[test]
fn a_keep_world_attach_rebases_before_a_local_write_in_the_same_run() -> io::Result<()> {
    // 508/2: the bill created at the origin is attached keeping its world and
    // moved to (0, 0, 0) in the same Run; it must land on the node, not stay
    // at the origin through a rebase deferred to the Run's fold.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(holder) = world.actors.create(60, 0, None, 0)? else {
        panic!("holder allocation failed");
    };
    let CreateOutcome::Created(bill) = world.actors.create(2018, 0, None, 0)? else {
        panic!("bill allocation failed");
    };
    for id in [holder, bill] {
        world.actors.get_mut(id).unwrap().data_attached = true;
    }
    let held = Placement {
        position: Vector3::new(-2170.0, -1.0, 2544.0),
        posture: Posture::from_yaw(1.3),
    };
    world.actors.get_mut(holder).unwrap().placement = held;
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 1,
        script: 2,
    };
    let actor = |id: ActorId, number| ActorRef {
        index: id.index,
        number,
        variant: 0,
    };
    world.apply_call(
        &mut NoAssets,
        origin,
        0x26,
        Call::AttachParent {
            child: actor(bill, 2018),
            parent: actor(holder, 60),
            name: NodeName::None,
            flags: 1,
        },
        &mut None,
        None,
    )?;
    let entry = world.actors.get_mut(bill).unwrap();
    entry.set_local_position(Vector3::ZERO);
    entry.set_local_posture(Posture::default());
    world.fold_attached_placement(&mut NoAssets, bill)?;
    let placed = world.actors.get(bill).unwrap().placement;
    for (got, want) in placed
        .position
        .as_array()
        .into_iter()
        .zip(held.position.as_array())
    {
        assert!((got - want).abs() < 1e-3, "{placed:?}");
    }
    assert!((placed.posture.yaw - held.posture.yaw).abs() < 1e-5);
    Ok(())
}

#[test]
fn a_plain_detach_makes_the_hand_relative_local_the_world_transform() -> io::Result<()> {
    // 502/5: Genius's stick is detached with flags 0 and leaves the scene.
    let (mut world, stick) = held_stick()?;
    detach(&mut world, stick, 0)?;
    let entry = world.actors.get(stick).unwrap();
    assert!(entry.attachment.is_none());
    assert_eq!(entry.placement.position.as_array(), [1.0, 2.0, 3.0]);
    assert_eq!(entry.placement.posture.yaw, 0.5);
    Ok(())
}

/// The child's world after the handler update AttachParent runs (vtable+60).
fn child_world(world: &mut World, stick: ActorId) -> io::Result<Placement> {
    world.refresh_bone_attached_world(&mut NoAssets, stick)?;
    Ok(world.actors.get(stick).unwrap().placement)
}

#[test]
fn a_rider_tilts_with_its_mounts_body_slope() -> io::Result<()> {
    // Escort (map 13), goat2: the rider's +0x208 is the cart, and its +0x90
    // repeats the cart's slope-tilted rows (rotate Run 29F3A8 -> 28B100).
    let (mut world, stick) = held_stick()?;
    let Some(Attachment::CharacterBone {
        parent, transform, ..
    }) = world.actors.get(stick).unwrap().attachment
    else {
        panic!("stick is not attached");
    };
    let mount = world.actors.get_mut(parent).unwrap();
    mount.data_attached = true;
    mount.placement = Placement {
        position: Vector3::new(-2592.0, -357.0, 11435.0),
        posture: Posture::from_yaw(0.55),
    };
    // Level: the handler matrix is the placement's, bit for bit.
    assert_eq!(mount.world_matrix(), mount.placement.matrix());
    let level = child_world(&mut world, stick)?;
    let expected = Placement::from_matrix(&crate::dynamics::multiply(
        &world.actors.get(parent).unwrap().placement.matrix(),
        &transform.local.matrix(),
    ));
    assert_eq!(level, expected);

    let mount = world.actors.get_mut(parent).unwrap();
    mount.rotate.set_body_slope_mode(1);
    for _ in 0..10 {
        mount
            .rotate
            .body_slope(Some((0x0200, [0.0, -0.98, 0.2])), 1.0);
    }
    let tilted_parent = mount.world_matrix();
    // The posture keeps the facing, so the tilt cannot compound.
    assert_eq!(mount.placement.posture, Posture::from_yaw(0.55));
    let tilted = child_world(&mut world, stick)?.matrix();
    let expected = crate::dynamics::multiply(&tilted_parent, &transform.local.matrix());
    for row in 0..3 {
        for column in 0..4 {
            let (got, want) = (tilted[row][column], expected[row][column]);
            assert!(
                (got - want).abs() < 1e-3,
                "[{row}][{column}] {got} vs {want}"
            );
        }
    }
    assert!(
        (tilted[1][3] - level.position.y).abs() > 0.1,
        "the tilt did not reach the rider"
    );
    Ok(())
}

#[test]
fn a_keep_world_detach_leaves_the_object_where_it_was() -> io::Result<()> {
    // 502/15: Hap keeps the parent's facing; the idle rotate class must not
    // restore the yaw he was attached with.
    let (mut world, stick) = held_stick()?;
    world
        .actors
        .get_mut(stick)
        .unwrap()
        .rotate
        .set_chara_posture(Posture::default());
    detach(&mut world, stick, 1)?;
    let entry = world.actors.get(stick).unwrap();
    assert!(entry.attachment.is_none());
    assert_eq!(entry.rotate.current, entry.placement.posture);
    assert_eq!(
        entry.placement.position.as_array(),
        [8219.0, -1381.0, 125.0]
    );
    Ok(())
}
