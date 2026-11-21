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
fn a_clone_keeps_only_rate_records_played_with_the_copy_flag() {
    let mut store = ActorStore::new();
    let source = attached(&mut store, 1);
    let rates = &mut store.get_mut(source).unwrap().auto_rate;
    assert!(rates.play_colour_rate(0x0e, 1, 5.0, None, [2.0; 3]));
    assert!(rates.play_transparency(0x80, 2, 5.0, None, 0.0));
    let Ok(CloneOutcome::Created(clone)) = store.create_clone(source, 0, 0x4000_00F0, 1) else {
        panic!("the clone is made");
    };
    let cloned = &store.get(clone).unwrap().auto_rate;
    assert!(!cloned.colour_is_working(1));
    assert_eq!(cloned.colour_rate(1), [1.0; 3]);
    assert!(cloned.transparency_is_working(2));
    let source = &store.get(source).unwrap().auto_rate;
    assert!(source.colour_is_working(1));
    assert!(source.transparency_is_working(2));
}
