use super::*;

#[test]
fn usa_move_radius_selects_broad20_and_visits_children_before_siblings() -> io::Result<()> {
    // Native DFS is Root0 -> child1 -> grandchild3 -> sibling2. A flat array
    // walk would incorrectly choose sibling2's99, while filtering volumes by
    // their disable/channel bits would incorrectly reject grandchild3's box.
    let state = CollisionRuntimeState::from_layout(CollisionControllerLayout {
        handler_present: true,
        nodes: vec![
            CollisionNode {
                volume_index: 0,
                broad_channel: 4,
                child_index: Some(1),
                ..Default::default()
            },
            CollisionNode {
                volume_index: 1,
                broad_channel: 4,
                child_index: Some(3),
                ..Default::default()
            },
            CollisionNode {
                volume_index: 3,
                broad_channel: 0x24,
                last_sibling: true,
                ..Default::default()
            },
            CollisionNode {
                volume_index: 2,
                broad_channel: 0xa0,
                volume_channel: 0xff,
                last_sibling: true,
                ..Default::default()
            },
        ],
        volume_count: 4,
        volume_words: vec![
            [0, 0, 0, 0x21, 0, 0, 0, 30000.0f32.to_bits()],
            [0, 0, 0, 0x21, 0, 0, 0, 1000.0f32.to_bits()],
            [7.0f32.to_bits(), 0, 0, 0x30, 0, 0, 0, 400.0f32.to_bits()],
            [0, 0, 0, 0x22, 0, 0, 0, 99.0f32.to_bits()],
        ],
    })?;
    assert_eq!(state.move_collision_radius(), 7.0);
    Ok(())
}

#[test]
fn actor_clone_has_null_rta_handler_even_when_source_volume_was_live() -> io::Result<()> {
    use crate::actors::{ActorStore, CloneOutcome, CreateOutcome};
    let mut actors = ActorStore::new();
    let CreateOutcome::Created(source) = actors.create(1141, 0, None, 0)? else {
        unreachable!()
    };
    let actor = actors.get_mut(source).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.animation.collision_fields =
        CollisionRuntimeState::from_layout(CollisionControllerLayout {
            handler_present: true,
            nodes: Vec::new(),
            volume_count: 1,
            volume_words: vec![[0, 0, 0, 0, 0, 0, 0, 400.0f32.to_bits()]],
        })?;
    let CloneOutcome::Created(clone) = actors.create_clone(source, 0, 0x4000_00f0, 1)? else {
        return Err(io::Error::other("collision source clone refused"));
    };
    assert!(
        actors
            .get(source)
            .unwrap()
            .animation
            .collision_fields
            .installed()
    );
    assert_eq!(
        actors
            .get(source)
            .unwrap()
            .animation
            .collision_fields
            .volumes()[0][7],
        400.0f32.to_bits()
    );
    assert!(
        actors
            .get(clone)
            .unwrap()
            .animation
            .collision_fields
            .installed()
    );
    assert!(
        !actors
            .get(clone)
            .unwrap()
            .animation
            .collision_fields
            .layout()
            .handler_present
    );
    assert!(
        actors
            .get(clone)
            .unwrap()
            .animation
            .collision_fields
            .volumes()
            .is_empty()
    );
    Ok(())
}
