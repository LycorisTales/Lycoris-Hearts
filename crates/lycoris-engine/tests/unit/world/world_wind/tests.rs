use super::*;

#[test]
fn create_tree_00252a54_force_owner_retires_independently_and_checkpoint_restores_it()
-> io::Result<()> {
    struct Assets {
        pack: Arc<MapWindPack>,
        calls: usize,
    }
    impl EventAssets for Assets {
        fn map_wind_pack(&mut self, map: u32) -> io::Result<Option<Arc<MapWindPack>>> {
            self.calls += 1;
            Ok((map == self.pack.map).then(|| Arc::clone(&self.pack)))
        }
    }
    let wind = WorldWind {
        node: 0,
        magnitude: 1.,
        randomness: 2.,
        direction: [0., -1., 0.],
        exclusion_mask: 0,
    };
    let mut assets = Assets {
        pack: Arc::new(MapWindPack {
            map: 42,
            winds: vec![wind],
            animation: None,
        }),
        calls: 0,
    };
    let mut world = World::new(
        lycoris_core::GameBuild::Debug,
        super::super::PlaybackPolicy::default(),
    );
    world.map.displayed = Some(42);
    world.world_wind_stage(&mut assets)?;
    assert_eq!(world.map_wind.winds, [wind]);
    assert!(world.map_particle_owner.is_none());
    world.map_wind.euler = [1., 2., 3.];
    world
        .map_wind
        .locals
        .push(lycoris_formats::ssf::TransformChannels {
            position: [4., 5., 6.],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
        });
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.world_wind_stage(&mut assets)?;
    assert_eq!(assets.calls, 1, "one installation per displayed map");
    world.map.displayed = None;
    world.world_wind_stage(&mut assets)?;
    assert!(world.map_wind.pack.is_none());
    assert!(world.map_wind.winds.is_empty());
    checkpoint.restore(&mut world)?;
    assert_eq!(world.map_wind.winds, [wind]);
    assert_eq!(world.map_wind.euler, [1., 2., 3.]);
    assert_eq!(world.map_wind.locals[0].position, [4., 5., 6.]);
    assert_eq!(world.map_wind.observed_map, Some(42));
    assert!(
        world
            .map_wind
            .pack
            .as_ref()
            .is_some_and(|pack| Arc::ptr_eq(pack, &assets.pack))
    );
    assert!(world.map_wind.retained_bytes() > assets.pack.retained_bytes());
    Ok(())
}
