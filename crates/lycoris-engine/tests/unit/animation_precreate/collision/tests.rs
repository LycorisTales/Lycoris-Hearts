use super::*;

fn radius_layout(tag: u8, extent_x: f32, radius: f32) -> CollisionControllerLayout {
    CollisionControllerLayout {
        handler_present: true,
        nodes: vec![CollisionNode {
            volume_index: 0,
            broad_channel: 0x20,
            last_sibling: true,
            ..CollisionNode::default()
        }],
        volume_count: 1,
        volume_words: vec![[
            extent_x.to_bits(),
            0,
            0,
            u32::from(tag),
            0,
            0,
            0,
            radius.to_bits(),
        ]],
    }
}

#[test]
fn usa_2a2160_move_radius_is_first_getscale_x_independent_of_shape_disable() -> io::Result<()> {
    // SetupCollisionData ignores the volume's disable bit and GetScale only
    // distinguishes kind0 boxes from every nonzero low-nibble shape.
    for (tag, expected) in [
        (0x20, 7.0),
        (0x30, 7.0),
        (0x21, 30000.0),
        (0x31, 30000.0),
        (0x22, 30000.0),
        (0x2f, 30000.0),
    ] {
        let state = CollisionRuntimeState::from_layout(radius_layout(tag, 7.0, 30000.0))?;
        assert_eq!(
            state.move_collision_radius(),
            expected,
            "native tag{tag:02x}"
        );
    }
    let mut null = radius_layout(0x21, 7.0, 30000.0);
    null.handler_present = false;
    assert_eq!(
        CollisionRuntimeState::from_layout(null)?.move_collision_radius(),
        0.0
    );
    let mut unmarked = radius_layout(0x21, 7.0, 30000.0);
    unmarked.nodes[0].broad_channel = 4;
    assert_eq!(
        CollisionRuntimeState::from_layout(unmarked)?.move_collision_radius(),
        0.0,
        "a hit volume without movement bit0x20 supplies no movement radius"
    );
    Ok(())
}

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
fn usa_move_radius_iterator_keeps_32_ancestor_cutoff_and_checked_source_bounds() -> io::Result<()> {
    for (depth, expected) in [(32usize, 75.0), (33, 0.0)] {
        let nodes = (0..=depth)
            .map(|index| CollisionNode {
                child_index: (index < depth).then_some(index + 1),
                volume_index: if index == depth { 0 } else { -1 },
                broad_channel: 0x20,
                last_sibling: true,
                ..Default::default()
            })
            .collect();
        let mut layout = radius_layout(0x21, 7.0, 75.0);
        layout.nodes = nodes;
        assert_eq!(
            CollisionRuntimeState::from_layout(layout)?.move_collision_radius(),
            expected
        );
    }
    let mut cyclic = radius_layout(0x21, 7.0, 75.0);
    cyclic.nodes[0].volume_index = -1;
    cyclic.nodes[0].child_index = Some(0);
    assert!(CollisionRuntimeState::from_layout(cyclic).is_err());
    let mut outside = radius_layout(0x21, 7.0, 75.0);
    outside.nodes[0].volume_index = 1;
    assert!(CollisionRuntimeState::from_layout(outside).is_err());
    Ok(())
}

#[test]
fn usa_move_radius_retains_live_cache_until_class_admission_and_clone_starts_zero() -> io::Result<()>
{
    use crate::actors::{ActorStore, CloneOutcome, CreateOutcome};
    let mut actors = ActorStore::new();
    let CreateOutcome::Created(source) = actors.create(1141, 0, None, 0)? else {
        unreachable!()
    };
    let actor = actors.get_mut(source).unwrap();
    actor.animation.collision_fields =
        CollisionRuntimeState::from_layout(radius_layout(0x21, 7.0, 30000.0))?;
    actor.attach_move_collision_classes()?;
    actor.data_attached = true;
    actor.anim.set_data_attached();
    let collision = &mut actor.animation.collision_fields;
    collision.set_move_collision_radius(220.0); // Guard.Process3C3650 writes+104
    collision.volume_mut(0).unwrap()[7] = 150.0f32.to_bits();
    assert_eq!(collision.move_collision_radius(), 220.0);
    let saved = collision.clone();
    let mut saved_digest = Vec::new();
    saved.fold_digest(&mut |word| saved_digest.push(word));
    collision.set_move_collision_radius(-0.0);
    let mut changed_digest = Vec::new();
    collision.fold_digest(&mut |word| changed_digest.push(word));
    assert_ne!(saved_digest, changed_digest);
    *collision = saved;
    assert_eq!(collision.move_collision_radius(), 220.0);
    // Mask1 recreates the class and immediately runs SetupCollisionData on
    // current150 volume data, rather than carrying old220 or authored30000.
    actor.detach_move_collision_option_classes()?;
    actor.attach_move_collision_classes()?;
    assert_eq!(
        actor.animation.collision_fields.move_collision_radius(),
        150.0
    );
    let CloneOutcome::Created(clone) = actors.create_clone(source, 0, 0x4000_00f0, 1)? else {
        unreachable!()
    };
    // Native CharacterClone29FB70 constructs its new+104 as0 and never calls
    // SetupCollisionData; its cloned animation also has a null RTA handler.
    assert_eq!(
        actors
            .get(clone)
            .unwrap()
            .animation
            .collision_fields
            .move_collision_radius(),
        0.0
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH pointing to the original USA ISO"]
fn usa_original_model_move_radius_matches_marked_volumes() -> io::Result<()> {
    use lycoris_formats::{source::open_source, vfs::Vfs};
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required for USA model data"))?;
    let source = open_source(std::path::Path::new(&path), 256 * 1024 * 1024)?;
    assert!(
        source
            .boot_names()
            .iter()
            .any(|name| name.starts_with("SLUS_212.62")),
        "movement-radius fixture must be original USA Radiata"
    );
    let mut vfs = Vfs::new(source.as_ref(), 256 * 1024 * 1024);
    for (address, expected) in [
        ("1207#0.1/2~0", 50.0),
        ("1207#0.3/2~0", 50.0),
        ("1519#0.1/2~0", 16.5),
        ("1519#0.3/2~0", 21.0),
    ] {
        let address = address.parse().map_err(io::Error::other)?;
        let bytes = vfs.read(&address)?;
        let collision =
            CollisionRuntimeState::from_layout(CollisionControllerLayout::from_rta_bytes(&bytes)?)?;
        assert_eq!(collision.move_collision_radius(), expected);
    }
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
                ..CollisionNode::default()
            },
            CollisionNode {
                name,
                volume_index: 4,
                ..CollisionNode::default()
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
