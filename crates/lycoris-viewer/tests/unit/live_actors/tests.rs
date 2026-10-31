use super::*;

fn character() -> LiveCharacter {
    // `4 - Map312`'s live character 1, field for field out of its own
    // `world.json`.
    LiveCharacter {
        slot: 0,
        number: 1,
        category: "Character".to_owned(),
        disk: 1207,
        modelling_member: 1,
        visible: true,
        no_render: false,
        object_matrix: [
            -0.995494,
            0.0,
            -0.09482563,
            205.24469,
            0.0,
            1.0,
            0.0,
            2070.0,
            0.09482563,
            0.0,
            -0.995494,
            -2860.0054,
            0.0,
            0.0,
            0.0,
            1.0,
        ],
        world_position: [205.24469, 2070.0, -2860.0054],
        identity_pivot: true,
        frame_pixel: Some([335.36566, 164.85455]),
        draw_target_pixel: Some([301.8291, 306.15845]),
        inside_viewport: true,
        behind_eye: false,
        data_slots: vec![
            DataSlot {
                slot: 0,
                kind: 1,
                member: 1,
                packed_set: 1025,
            },
            DataSlot {
                slot: 1,
                kind: 2,
                member: 1,
                packed_set: 2049,
            },
        ],
        running: Some(RunningBlock {
            clip_word: 0x0000_0001,
            animation_slot: 0,
            clip_index: 1,
            kods_member: 2,
            blend_frames_t: 10.0,
        }),
        frame_counter: 98.0,
        blending: false,
        controller_entries: Some(221),
        controller_length: Some(100.0),
        equipment: Vec::new(),
    }
}

/// A minimal draw item; only the paint-order key fields matter here.
fn item(model_index: u32, node_index: u32, bucket: u8) -> lycoris_render::paint::DrawItem {
    lycoris_render::paint::DrawItem {
        name: None,
        model_index,
        node_index,
        record_index: 0,
        render_pass: 0,
        clone_passes: 0,
        bucket,
        blend: lycoris_render::blend::BlendMode::Opaque,
        texture: None,
        triangles: 1,
        inherits_state: false,
        textured: false,
        two_sided: false,
        zmsk: Some(false),
        lit: false,
        second_pass: false,
        sphere_map: false,
        shadow: false,
        screen_locked: false,
        colour_sum: 0.0,
        sphere: None,
        forced_sort_depth: None,
    }
}

#[test]
fn live_actors_paint_after_the_map_in_the_composed_scene_order() -> io::Result<()> {
    let actors = PreparedActors {
        actors: vec![
            ActorPackage {
                label: "1207#0.1/1~0".to_owned(),
                character_slot: 0,
                number: 1,
                category: "Character".to_owned(),
                disk: 1207,
                bytes: Vec::new(),
                pose: ScenePose::stored(),
                root: root_matrices(&character().object_matrix)?,
                model_index: 1,
                clip: None,
                frame: 0.0,
                frame_pixel: Some([0.0; 2]),
                draw_target_pixel: Some([0.0; 2]),
                inside_viewport: true,
                unbound_tracks: 0,
                refused_channels: 0,
                tracks: 0,
                notes: Vec::new(),
            },
            ActorPackage {
                label: "1540#0.1/1~0".to_owned(),
                character_slot: 1,
                number: 1029,
                model_index: 2,
                disk: 1540,
                bytes: Vec::new(),
                pose: ScenePose::stored(),
                root: root_matrices(&character().object_matrix)?,
                category: "Character".to_owned(),
                clip: None,
                frame: 0.0,
                frame_pixel: Some([0.0; 2]),
                draw_target_pixel: Some([0.0; 2]),
                inside_viewport: true,
                unbound_tracks: 0,
                refused_channels: 0,
                tracks: 0,
                notes: Vec::new(),
            },
        ],
        ..PreparedActors::default()
    };
    let (packages, live) = actors.packages();
    assert_eq!(packages.len(), 2);
    assert_eq!(live.len(), 2);
    // A character is a caster, never a receiver, and carries no root
    // translation of its own: the whole placement is the object matrix.
    for package in &packages {
        assert!(!package.receiver);
        assert!(!package.focus);
        assert_eq!(package.position, [0.0; 3]);
        assert!(package.hidden_nodes.is_empty());
    }
    assert_eq!(
        packages
            .iter()
            .map(|package| package.model_index)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert!(live.iter().all(Option::is_some));

    // Bucket 0 is unsorted, so its order is the object array's: the map's
    // items first, then each character's in slot order.
    let list = lycoris_render::paint::PaintList {
        items: vec![
            item(2, 4, 0),
            item(0, 9, 0),
            item(1, 3, 0),
            item(0, 1, 0),
            item(1, 0, 0),
        ],
    };
    let order = list.paint_order([0.0; 3], lycoris_render::paint::DepthPolicy::default())?;
    let models: Vec<u32> = order
        .iter()
        .filter_map(|index| list.items.get(*index).map(|item| item.model_index))
        .collect();
    assert_eq!(models, vec![0, 0, 1, 1, 2]);

    let nodes: Vec<u32> = order
        .iter()
        .filter_map(|index| list.items.get(*index).map(|item| item.node_index))
        .collect();
    assert_eq!(nodes, vec![1, 9, 0, 3, 4]);
    Ok(())
}

#[test]
fn a_hidden_or_no_render_character_is_not_submitted() {
    // `1 - Map6`'s object 2213 carries both bits; either alone is enough.
    assert!(character().submits());
    assert!(
        !LiveCharacter {
            visible: false,
            ..character()
        }
        .submits()
    );
    assert!(
        !LiveCharacter {
            no_render: true,
            ..character()
        }
        .submits()
    );
}
