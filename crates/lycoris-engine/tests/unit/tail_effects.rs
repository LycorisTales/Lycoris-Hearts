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
fn character_mosaic_defaults_clamp_and_draw_after_the_second_run() {
    let mut mosaic = CharacterMosaic::new(owner(), 7, *b"Root\0\0\0\0\0\0\0\0\0\0\0\0", 0, 41);
    // CMosaicFilter ctor 3068A0: intensity 1, distance 50, level 2.
    assert_eq!(
        (mosaic.level, mosaic.distance, mosaic.intensity),
        (2, 50.0, 1.0)
    );
    mosaic.set_level(9);
    assert_eq!(mosaic.level, 2, "SetMosaicLevel takes 2 above 2");
    mosaic.set_level(0);
    mosaic.position = Some([1.0, 2.0, 3.0]);
    assert_eq!(mosaic.draw(), None, "InitObject's hide flag holds two Runs");
    mosaic.warmup = 0;
    let draw = mosaic.draw().unwrap();
    assert_eq!((draw.mask, draw.registration, draw.shape), (0x1FD, 41, 0));
}
