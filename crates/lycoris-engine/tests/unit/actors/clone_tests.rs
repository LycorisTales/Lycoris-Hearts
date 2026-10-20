use super::*;

fn attached(store: &mut ActorStore, number: u32) -> ActorId {
    let Ok(outcome) = store.create(number, 0, None, 0) else {
        panic!("the slot array accepts a create");
    };
    let CreateOutcome::Created(id) = outcome else {
        panic!("the create did not take a free slot");
    };
    if let Some(actor) = store.get_mut(id) {
        actor.data_attached = true;
    }
    id
}

#[test]
fn native_attachment_prepend_survives_reattach_and_store_checkpoint() -> io::Result<()> {
    let mut store = ActorStore::new();
    let parent = attached(&mut store, 1);
    let first = attached(&mut store, 2);
    let second = attached(&mut store, 3);
    let leaf = attached(&mut store, 4);
    let attachment = |parent| {
        Some(Attachment::CharacterBone {
            parent,
            bone: [0; 16],
            transform: crate::placement::AttachedTransform::default(),
        })
    };
    store.set_attachment_native(first, attachment(parent))?;
    store.set_attachment_native(second, attachment(parent))?;
    store.set_attachment_native(leaf, attachment(second))?;
    assert_eq!(store.children_native(parent), [second, first]);
    assert_eq!(
        store.descendants_native(parent),
        [parent, second, leaf, first]
    );
    let mut checkpoint = store.clone();
    store.set_attachment_native(first, None)?;
    store.set_attachment_native(first, attachment(parent))?;
    checkpoint.set_attachment_native(first, None)?;
    checkpoint.set_attachment_native(first, attachment(parent))?;
    assert_eq!(store.children_native(parent), [first, second]);
    assert_eq!(
        checkpoint.children_native(parent),
        store.children_native(parent)
    );
    assert_eq!(
        checkpoint.get(first).unwrap().attachment_serial,
        store.get(first).unwrap().attachment_serial
    );
    assert!(store.remove(parent));
    assert!(store.get(first).unwrap().attachment.is_none());
    assert_eq!(store.get(first).unwrap().attachment_serial, 0);
    Ok(())
}

#[test]
fn a_clone_keeps_the_number_and_takes_the_bustup_variant() {
    let mut store = ActorStore::new();
    let source = attached(&mut store, 1);
    let Ok(outcome) = store.create_clone(source, CLONE_WITH_CHILDREN, 0x4000_00F0, 4) else {
        panic!("the clone is made");
    };
    let CloneOutcome::Created(clone) = outcome else {
        panic!("the clone was refused");
    };
    let Some(cloned) = store.get(clone) else {
        panic!("the clone is live");
    };
    assert_eq!(cloned.number, 1, "character create(clone, source+0x00)");
    assert_eq!(cloned.packed, 0x4000_00F0, "the retail clone's own word");
    assert_eq!(cloned.clone_of, Some(source), "+0x50 points at the source");
    assert!(cloned.data_attached, "clone shares the model");
    assert_eq!(cloned.created_tick, 4);
    assert_eq!(
        store.get(source).and_then(|actor| actor.clone_next),
        Some(clone),
        "+0x54 links the source to its newest clone"
    );
    assert_eq!(store.clones_of(source).count(), 1);
}

#[test]
fn a_clone_starts_with_fresh_movement_controller() {
    let mut store = ActorStore::new();
    let source = attached(&mut store, 1);
    let source_actor = store.get_mut(source).unwrap();
    assert!(
        source_actor
            .movement
            .vibration_position(crate::movement::VibrationParams {
                attribute: 1,
                count: crate::movement::VibrationCount::Frames(4.0),
                field_0c: 0.0,
                field_10: 1.0,
                field_14: 0.0,
                field_18: 10.0,
                field_1c: 0.0,
                field_20: 0.0,
                field_24: 0.0,
            })
    );
    source_actor
        .movement
        .catch_camera_position(crate::movement::catch_camera_params([3.0, 1.0, 2.0, 6.0]));
    let Ok(CloneOutcome::Created(clone)) = store.create_clone(source, 0, 0x4000_00F0, 1) else {
        panic!("the clone is made");
    };
    let cloned = store.get(clone).unwrap();
    assert_eq!(cloned.movement.state(), crate::movement::move_state::IDLE);
    assert_eq!(cloned.movement.vibration(), None);
    assert_eq!(cloned.movement.catch_camera(), None);
    assert!(!cloned.movement.has_special_state());
    assert_eq!(
        store.get(source).unwrap().movement.state(),
        crate::movement::move_state::VIBRATION
    );
}

#[test]
fn a_clone_starts_with_fresh_dynamics_runtime() -> io::Result<()> {
    let mut store = ActorStore::new();
    let source = attached(&mut store, 1);
    let skeleton = crate::dynamics::Skeleton::new(&[], &[], crate::dynamics::IDENTITY)?;
    let mut rig = crate::dynamics::Rig::new(Vec::new(), skeleton, None)?;
    let _ = rig.advance(crate::dynamics::Tick {
        tick: 480,
        ..crate::dynamics::Tick::default()
    });
    if let Some(actor) = store.get_mut(source) {
        actor.dynamics = Some(Box::new(crate::world::DynamicsRig::new(rig, Vec::new())));
        actor.dynamics_asked = true;
        actor.dynamics_overrides = 7;
        actor.dynamics_applied = 6;
        actor.dynamics_blend_serial = 3;
        actor.dynamics_blend_frames = 5.0;
    }
    let CloneOutcome::Created(clone) =
        store.create_clone(source, CLONE_WITH_CHILDREN, 0x4000_00F0, 485)?
    else {
        return Err(io::Error::other("the clone was refused"));
    };
    let cloned = store
        .get(clone)
        .ok_or_else(|| io::Error::other("the clone is not live"))?;
    let cloned_rig = cloned
        .dynamics
        .as_ref()
        .ok_or_else(|| io::Error::other("the clone has no fresh rig"))?;
    assert!(
        cloned.dynamics_asked,
        "the clone's handler already constructed its manager"
    );
    assert_eq!(
        cloned_rig.rig.last_tick(),
        None,
        "the source manager's last Run is not copied"
    );
    assert_eq!(cloned.dynamics_overrides, 0);
    assert_eq!(cloned.dynamics_applied, 0);
    assert_eq!(cloned.dynamics_blend_serial, 0);
    assert_eq!(cloned.dynamics_blend_frames, 0.0);
    assert_eq!(
        store
            .get(source)
            .and_then(|actor| actor.dynamics.as_ref())
            .and_then(|rig| rig.rig.last_tick()),
        Some(480),
        "the source keeps its running joint store"
    );
    Ok(())
}

#[test]
fn the_two_console_refusals_take_no_slot() {
    let mut store = ActorStore::new();
    let bare = match store.create(2, 0, None, 0) {
        Ok(CreateOutcome::Created(id)) => id,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(
        store.create_clone(bare, 0, 0x4000_00F0, 0).ok(),
        Some(CloneOutcome::NoModel)
    );
    assert_eq!(store.live(), 1);
    let source = attached(&mut store, 3);
    let Ok(CloneOutcome::Created(clone)) = store.create_clone(source, 0, 0x4000_00F0, 0) else {
        panic!("the clone is made");
    };
    assert_eq!(
        store.create_clone(clone, 0, 0x4000_00F0, 0).ok(),
        Some(CloneOutcome::SourceIsClone)
    );
}

#[test]
fn clone_retargets_live_named_rate_by_first_handler_name() -> io::Result<()> {
    use crate::animation_colour::{
        ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId, ModelColourState,
    };
    let mut store = ActorStore::new();
    let source = attached(&mut store, 1);
    let nodes = (0..3)
        .map(|index| {
            let mut name = [0; 16];
            let label: &[u8] = if index == 0 { b"root" } else { b"duplicate" };
            name[..label.len()].copy_from_slice(label);
            let object = ColourObjectId {
                tree_offset: 0,
                node: index,
            };
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name_hash: label.iter().map(|byte| u32::from(*byte)).sum(),
                name,
                object,
                destination: ColourDestination::Mesh(object),
            }
        })
        .collect();
    let actor = store.get_mut(source).unwrap();
    actor.animation.colours = Some(ModelColourState::new(std::sync::Arc::new(
        ColourModelLayout { nodes },
    ))?);
    assert!(
        actor
            .auto_rate
            .play_colour_rate_nodes(&[2], 0, 0, 4.0, None, [0.2; 3])
    );
    let CloneOutcome::Created(clone) = store.create_clone(source, 0, 0x4000_00F0, 1)? else {
        return Err(io::Error::other("clone refused"));
    };
    let cloned = store.get(clone).unwrap();

    assert_eq!(
        cloned.auto_rate.named_rate(2).unwrap().colour_rate(0),
        [1.0; 3]
    );
    assert_eq!(cloned.auto_rate.active_record_targets(), vec![(1, 3)]);
    assert_eq!(
        store.get(source).unwrap().auto_rate.active_record_targets(),
        vec![(2, 3)]
    );
    assert!(!cloned.status_bit1);
    Ok(())
}

#[test]
fn flag_bit_eight_clones_the_children() {
    let mut store = ActorStore::new();
    let source = attached(&mut store, 1);
    let child = attached(&mut store, 3001);
    if let Some(actor) = store.get_mut(child) {
        actor.attachment = Some(Attachment::CharacterBone {
            parent: source,
            bone: [7; 16],
            transform: crate::placement::AttachedTransform::default(),
        });
    }
    let Ok(CloneOutcome::Created(clone)) =
        store.create_clone(source, CLONE_WITH_CHILDREN, 0x4000_00F0, 0)
    else {
        panic!("the clone is made");
    };
    let Some(cloned_child) = store
        .iter()
        .find(|actor| actor.clone_of == Some(child))
        .map(|actor| actor.id)
    else {
        panic!("the child was cloned too");
    };
    assert!(matches!(
        store.get(cloned_child).and_then(|actor| actor.attachment),
        Some(Attachment::CharacterBone { parent, bone, .. })
            if parent == clone && bone == [7; 16]
    ));
    // Without the bit the children stay behind.
    let mut plain = ActorStore::new();
    let source = attached(&mut plain, 1);
    let child = attached(&mut plain, 3001);
    if let Some(actor) = plain.get_mut(child) {
        actor.attachment = Some(Attachment::CharacterBone {
            parent: source,
            bone: [0; 16],
            transform: crate::placement::AttachedTransform::default(),
        });
    }
    assert!(plain.create_clone(source, 0, 0x4000_00F0, 0).is_ok());
    assert_eq!(plain.live(), 3, "source, child and one clone");
}

#[test]
fn a_cloned_held_weapon_keeps_its_grip_in_the_clone_hand() -> io::Result<()> {
    let mut store = ActorStore::new();
    let warc = attached(&mut store, 112);
    let sword = attached(&mut store, 3007);
    let mut bone = [0; 16];
    bone[..9].copy_from_slice(b"HandBox_R");
    let grip = Placement {
        position: crate::placement::Vector3 {
            x: 0.5,
            y: 0.0,
            z: -1.0,
        },
        posture: crate::placement::Posture {
            pitch: -0.244_346_11,
            yaw: -0.087_266_475,
            roll: 3.054_326_3,
        },
    };
    store.set_attachment_native(
        sword,
        Some(Attachment::CharacterBone {
            parent: warc,
            bone,
            transform: crate::placement::AttachedTransform {
                local: grip,
                resolved: true,
                ..Default::default()
            },
        }),
    )?;
    let CloneOutcome::Created(clone) =
        store.create_clone(warc, CLONE_WITH_CHILDREN, 0x4000_00F0, 1254)?
    else {
        return Err(io::Error::other("the clone was refused"));
    };
    let [held] = store.children_native(clone)[..] else {
        return Err(io::Error::other("the sword was not cloned with Warc"));
    };
    // CreateCloneCharacter 282C80..282D2C: the child's handler position and
    // rotation become the clone's local before AttachParent(flags 0), so the
    // first fold already puts the blade in the portrait's hand.
    let Some(Attachment::CharacterBone {
        parent,
        bone: held_bone,
        transform,
    }) = store.get(held).and_then(|actor| actor.attachment)
    else {
        return Err(io::Error::other("the cloned sword is not attached"));
    };
    assert_eq!((parent, held_bone), (clone, bone));
    assert_eq!(transform.local, grip);
    assert!(!transform.resolved && !transform.keep_world);
    Ok(())
}
