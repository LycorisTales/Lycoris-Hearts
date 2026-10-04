use super::*;

fn owner() -> ActorId {
    ActorId {
        index: 7,
        generation: 2,
    }
}
fn anchors() -> [TailAnchor; 2] {
    std::array::from_fn(|node| TailAnchor {
        object: ColourObjectId {
            tree_offset: 0x120,
            node,
        },
        node: node as u32,
        name: if node == 0 {
            *b"TracDummy01\0\0\0\0\0"
        } else {
            *b"TracDummy02\0\0\0\0\0"
        },
    })
}
fn parameters() -> TailParameters {
    TailParameters {
        width: 4,
        subdivisions: 1,
        colour: [0xff50_0a64, 0x7f28_3c80],
        transparent_mode: 1,
    }
}
fn frame(x: f32) -> TailFrame {
    TailFrame {
        root: [10.0, 20.0, 30.0],
        points: [[x, 21.0, 30.0], [x, 23.0, 30.0]],
        visibility: 1.0,
        halted: false,
        model_present: true,
        owner_no_render: false,
    }
}
fn make() -> TailStore {
    let mut store = TailStore::default();
    assert!(
        store
            .create(
                owner(),
                3,
                anchors(),
                parameters(),
                None,
                frame(1.0),
                TailLimits::default()
            )
            .unwrap()
    );
    store
}
fn digest(store: &TailStore) -> Vec<u32> {
    let mut words = Vec::new();
    store.fold_digest(&mut |word| words.push(word));
    words
}

#[test]
fn authored_pairs_build_a_world_mesh_with_the_native_alpha_ramp() {
    let mut store = make();
    let effect = &mut store.effects_mut()[0];
    assert!(effect.draw().is_none()); // Seed pair has no strip predecessor.
    assert!(!effect.run(frame(2.0), false));
    assert!(!effect.run(frame(3.0), false));
    let draw = effect.draw().unwrap();
    assert_eq!(draw.vertices.len(), 12);
    assert_eq!(
        draw.vertices[..4]
            .iter()
            .map(|v| v.position)
            .collect::<Vec<_>>(),
        [
            [3.0, 21.0, 30.0],
            [3.0, 23.0, 30.0],
            [2.0, 21.0, 30.0],
            [2.0, 23.0, 30.0]
        ]
    );
    assert_eq!(
        draw.vertices.iter().map(|v| v.rgba[3]).collect::<Vec<_>>(),
        [160, 160, 120, 120, 120, 120, 80, 80, 80, 80, 40, 40]
    );
    assert_eq!(draw.vertices[0].rgba, [100, 10, 80, 160]);
    assert_eq!(draw.vertices[1].rgba, [128, 60, 40, 160]);
    assert_eq!(draw.vertices[0].uv, [0.0, 0.0]);
    assert_eq!(draw.sphere, [10.0, 20.0, 30.0, 400.0]);
    assert!(draw.forced_transparent && draw.fog);
}

#[test]
fn root_motion_rebases_history_instead_of_dragging_old_points() {
    let mut store = make();
    let effect = &mut store.effects_mut()[0];
    effect.run(frame(2.0), false);
    effect.run(frame(3.0), false);
    let mut moved = frame(4.0);
    moved.root = [50.0, 20.0, 30.0];
    effect.run(moved, false);
    let draw = effect.draw().unwrap();
    assert_eq!(draw.vertices[0].position, [4.0, 21.0, 30.0]);
    assert_eq!(draw.vertices[2].position, [3.0, 21.0, 30.0]);
    assert_eq!(draw.vertices[6].position, [2.0, 21.0, 30.0]);
}

#[test]
fn texture_uvs_keep_native_integer_half_texel_quantization() {
    let mut store = TailStore::default();
    let texture = Arc::new(TailTexture {
        bytes: Arc::from([0u8; 32]),
        content_digest: "native-texture".into(),
        fis_offset: 0,
        csa: 0,
        width: 64,
        height: 32,
    });
    store
        .create(
            owner(),
            3,
            anchors(),
            parameters(),
            Some(texture.clone()),
            frame(1.0),
            TailLimits::default(),
        )
        .unwrap();
    let effect = &mut store.effects_mut()[0];
    effect.run(frame(2.0), false);
    let draw = effect.draw().unwrap();
    assert_eq!(draw.vertices[0].uv, [32.0 / 4096.0, 64.0 / 4096.0]);
    assert_eq!(draw.vertices[1].uv, [32.0 / 4096.0, 4160.0 / 4096.0]);
    assert_eq!(draw.vertices[2].uv, [1056.0 / 4096.0, 64.0 / 4096.0]);
    assert!(Arc::ptr_eq(draw.texture.as_ref().unwrap(), &texture));
}

#[test]
fn pause_halt_and_invisibility_preserve_the_native_order() {
    let mut store = make();
    store.set_settings(
        owner(),
        3,
        TailSettings {
            delete_when_invisible: Some(true),
            fog: Some(false),
            forced_transparent: Some(false),
        },
    );
    let snapshot = digest(&store);
    let mut hidden = frame(2.0);
    hidden.visibility = 0.0;
    hidden.owner_no_render = true;
    assert!(!store.effects_mut()[0].run(hidden, true));
    assert_eq!(digest(&store), snapshot); // App pause skips Radi's whole branch.
    hidden.halted = true;
    assert!(!store.effects_mut()[0].run(hidden, false));
    assert_eq!(store.effects()[0].head(), 4);
    assert!(store.effects_mut()[0].draw().is_none());
    hidden.halted = false;
    assert!(store.effects_mut()[0].run(hidden, false));
    let mut threshold = frame(2.0);
    threshold.visibility = f32::from_bits(0x3a83_126f);
    assert!(!make().effects_mut()[0].run(threshold, false));
}

#[test]
fn clear_retains_head_counter_material_and_checkpoint_replay() {
    let mut store = make();
    store.effects_mut()[0].run(frame(2.0), false);
    store.effects_mut()[0].run(frame(3.0), false);
    let before = store.effects()[0].head();
    let live = store.effects()[0].live_count();
    let mut replay = store.clone();
    for staged in [&mut store, &mut replay] {
        let effect = &mut staged.effects_mut()[0];
        effect.clear(frame(7.0));
        assert_eq!(effect.head(), (before + 4) % 5);
        assert_eq!(effect.live_count(), live + 1); // Native Init does not reset +3A.
        effect.run(frame(8.0), false);
        let draw = effect.draw().unwrap();
        assert_eq!(draw.transparent_mode, 1);
        assert_eq!(draw.vertices[0].rgba, [100, 10, 80, 160]);
    }
    assert_eq!(digest(&store), digest(&replay));
}

#[test]
fn duplicate_ids_are_group_members_and_all_are_deleted_in_creation_order() {
    let mut store = make();
    store
        .create(
            owner(),
            3,
            anchors(),
            parameters(),
            None,
            frame(2.0),
            TailLimits::default(),
        )
        .unwrap();
    store
        .create(
            owner(),
            4,
            anchors(),
            parameters(),
            None,
            frame(3.0),
            TailLimits::default(),
        )
        .unwrap();
    assert_eq!(
        store.effects().iter().map(|e| e.serial).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    store.delete(owner(), 3);
    assert_eq!(
        store
            .effects()
            .iter()
            .map(|e| (e.id, e.serial))
            .collect::<Vec<_>>(),
        [(4, 2)]
    );
    store.release(owner());
    assert!(store.effects().is_empty());
}

#[test]
fn refused_same_node_and_bounded_allocation_do_not_publish_partial_effects() {
    let mut store = make();
    let before = digest(&store);
    assert!(
        !store
            .create(
                owner(),
                3,
                [anchors()[0]; 2],
                parameters(),
                None,
                frame(2.0),
                TailLimits::default()
            )
            .unwrap()
    );
    assert!(
        store
            .create(
                owner(),
                4,
                anchors(),
                parameters(),
                None,
                frame(3.0),
                TailLimits {
                    effects: 1,
                    ..TailLimits::default()
                }
            )
            .is_err()
    );
    assert_eq!(digest(&store), before);
}

#[test]
fn subdivision_intermediates_follow_the_native_quadratic_fit_not_linear_edges() {
    let points = [
        [0.0, 0.0, 0.0],
        [1.0, 2.0, 0.0],
        [4.0, 4.0, 0.0],
        [9.0, 6.0, 0.0],
    ];
    let tangents = native_tangents(points);
    let sample = sample_hermite(points, tangents, 0.005);
    // Native .01-key CalcTangent doubles an interior tangent's time span;
    // this curve therefore differs from the linear midpoint [0.5,1,0].
    assert!(sample[0] < 0.5 && sample[1] < 1.0);
    assert_eq!(sample[2], 0.0);
    let mut store = TailStore::default();
    store
        .create(
            owner(),
            3,
            anchors(),
            TailParameters {
                subdivisions: 2,
                ..parameters()
            },
            None,
            frame(1.0),
            TailLimits::default(),
        )
        .unwrap();
    let mut replay = store.clone();
    for x in [2.0, 5.0, 9.0, 14.0, 20.0, 27.0, 35.0] {
        store.effects_mut()[0].run(frame(x), false);
        replay.effects_mut()[0].run(frame(x), false);
        assert_eq!(
            store.effects_mut()[0].draw(),
            replay.effects_mut()[0].draw()
        );
    }
    assert_eq!(digest(&store), digest(&replay));
}
