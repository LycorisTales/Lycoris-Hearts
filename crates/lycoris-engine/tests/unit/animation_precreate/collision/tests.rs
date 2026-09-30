use super::*;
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

#[test]
fn collision_search_uses_first_name_signed_volume_and_selector_field() {
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Body");
    let layout = CollisionControllerLayout {
        handler_present: true,
        nodes: vec![
            CollisionNode {
                name,
                volume_index: 2,
            },
            CollisionNode {
                name,
                volume_index: 4,
            },
        ],
        volume_count: 8,
        volume_words: vec![[0; 8]; 8],
    };
    assert_eq!(
        layout.resolve_checked(&name, &1i32.to_le_bytes(), 0xf2),
        Ok(Some(CollisionResolvedTarget {
            node: 0,
            volume: 3,
            field_offset: 8
        }))
    );
    assert_eq!(
        layout.resolve_checked(&name, &(-1i32).to_le_bytes(), 0xf0),
        Ok(Some(CollisionResolvedTarget {
            node: 0,
            volume: 1,
            field_offset: 0
        }))
    );
    assert!(
        layout
            .resolve_checked(&name, &7i32.to_le_bytes(), 0xf0)
            .is_err()
    );
    let absent = CollisionControllerLayout::default();
    assert_eq!(absent.resolve_checked(&name, &[], 0xf3), Ok(None));
    let missing = CollisionControllerLayout {
        nodes: vec![],
        ..layout
    };
    assert_eq!(
        missing.resolve_checked(&name, &0i32.to_le_bytes(), 0xf0),
        Ok(None)
    );
    assert!(
        missing
            .resolve_checked(&name, &0i32.to_le_bytes(), 0xf1)
            .is_err()
    );
}
