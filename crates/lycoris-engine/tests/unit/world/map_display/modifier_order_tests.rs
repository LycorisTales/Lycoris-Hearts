use super::*;
use crate::wave_modifier::{WaveKind, WaveLayout, WaveOwner, WaveRuntime};

fn dropping_wave() -> Arc<WaveLayout> {
    Arc::new(WaveLayout {
        owners: vec![WaveOwner {
            mesh: crate::animation_colour::ColourObjectId {
                tree_offset: 0,
                node: 0,
            },
            modifier_node: 1,
            kind: WaveKind::Height,
            width: 2,
            height: 2,
            scale: 1.0,
            speed: 0.0,
            drop: 1.0,
            random_drop: true,
            unmasked: true,
            mask: Arc::from(vec![0u32; 16]),
            seed: None,
            tree: 0,
            name: [0; 16],
            category: 0,
            node_type: 1,
            instanced: false,
            facing: Default::default(),
            sphere: ([0.0; 3], 1.0),
            static_world: None,
            root: None,
        }],
        ..WaveLayout::default()
    })
}

/// The level-11 modifier tasks are appended as each object is set and walked
/// oldest first, so the wave draws follow the trees' creation order, not the
/// character slot order.
#[test]
fn wave_modifiers_draw_in_tree_creation_order() {
    let mut world = super::super::World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    let mut ids = Vec::new();
    for number in [7, 8] {
        let crate::actors::CreateOutcome::Created(id) =
            world.actors.create(number, 0, None, 0).unwrap()
        else {
            panic!("expected created actor");
        };
        ids.push(id);
    }
    let mut random = crate::rng::EngineRandom::from_seed(5);
    // Slot 0's tree was created after slot 1's.
    for (id, serial) in ids.iter().zip([2u64, 1]) {
        let actor = world.actors.get_mut(*id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        let mut waves = WaveRuntime::new(
            lycoris_core::DiskIndex(0),
            None,
            dropping_wave(),
            &mut random,
        );
        waves.task_serial = serial;
        actor.waves = Some(Box::new(waves));
    }
    let mut expected_random = random.clone();
    let mut first = world.actors.get(ids[1]).unwrap().waves.clone().unwrap();
    let mut second = world.actors.get(ids[0]).unwrap().waves.clone().unwrap();
    first.run(1.0, &mut expected_random, &[]);
    second.run(1.0, &mut expected_random, &[]);

    world
        .run_wave_modifiers(&mut super::super::NoAssets, 60.0, &mut random)
        .unwrap();
    assert_eq!(
        world.actors.get(ids[1]).unwrap().waves.as_deref(),
        Some(&*first)
    );
    assert_eq!(
        world.actors.get(ids[0]).unwrap().waves.as_deref(),
        Some(&*second)
    );
    assert_eq!(random.state(), expected_random.state());
}

/// Attaching data builds each new tree's flares once; the Modifiers phase that
/// follows must not draw them again.
#[test]
fn one_map_attach_draws_its_flares_exactly_once() {
    use lycoris_formats::lens_flare::{Element, FlareShape, LensFlare, Shape};
    let owner = crate::lens_flare::LensFlareOwner {
        id: crate::animation_colour::ColourObjectId {
            tree_offset: 0,
            node: 0,
        },
        definition: Arc::new(LensFlare {
            colour: 0,
            intensity: 1.0,
            flag_23c: false,
            screen_wash: false,
            elements: vec![Element {
                position: 0.0,
                alpha: 1.0,
                shape: Shape::Flare(FlareShape {
                    centre: 0,
                    edge: 0,
                    streaks: 2,
                    rays: 1,
                    length: [1.0, 2.0],
                    width: [1.0, 2.0],
                    length_jitter: 1.0,
                    width_jitter: 1.0,
                    step: 0.0,
                }),
            }],
        }),
    };
    let pack = Arc::new(Pack {
        map: 1,
        nodes: Vec::new(),
        volumes: Vec::new(),
        descendants: Vec::new(),
        auto_rate: Default::default(),
        palette: Default::default(),
        palette_tree_offset: 0,
        waves: WaveLayout {
            lens_flares: vec![owner.clone()],
            ..WaveLayout::default()
        },
        projectors: Vec::new(),
        project_boxes: Vec::new(),
        multipass_sizes_log2: Vec::new(),
    });
    struct Assets(Arc<Pack>);
    impl super::super::EventAssets for Assets {
        fn map_display_pack(&mut self, map: u32) -> io::Result<Option<Arc<Pack>>> {
            Ok((map == self.0.map).then(|| Arc::clone(&self.0)))
        }
    }
    let mut assets = Assets(pack);
    let mut world = super::super::World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.map.displayed = Some(1);
    let mut random = crate::rng::EngineRandom::from_seed(11);
    let mut expected = random.clone();
    let _ = crate::lens_flare::create(&[owner], &mut expected);

    let resource = super::super::MapResource {
        map: 1,
        serial: 1,
        disk: None,
    };
    world
        .map_tree_created(&mut assets, resource, &mut random)
        .unwrap();
    assert_eq!(random.state(), expected.state());
    for _ in 0..2 {
        world
            .run_wave_modifiers(&mut assets, 1.0, &mut random)
            .unwrap();
    }
    assert_eq!(
        random.state(),
        expected.state(),
        "the Modifiers phase drew them again"
    );
}

/// A character clone's tree builds its flares itself, so the copied runtime
/// is rebuilt with the shared Random; without one it is left for the
/// Modifiers phase.
#[test]
fn a_clone_rebuilds_its_flares_with_the_shared_random() {
    let mut world = super::super::World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0).unwrap()
    else {
        panic!("expected created actor");
    };
    let layout = Arc::new(WaveLayout::default());
    let mut random = crate::rng::EngineRandom::from_seed(3);
    world.actors.get_mut(id).unwrap().waves = Some(Box::new(WaveRuntime::new(
        lycoris_core::DiskIndex(0),
        None,
        Arc::clone(&layout),
        &mut random,
    )));
    world.clone_tree_created(id, Some(&mut random));
    assert!(world.actors.get(id).unwrap().waves.is_some());
    world.clone_tree_created(id, None);
    assert!(world.actors.get(id).unwrap().waves.is_none());
}
