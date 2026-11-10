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

fn identity() -> [[f32; 4]; 4] {
    std::array::from_fn(|r| std::array::from_fn(|c| if r == c { 1.0 } else { 0.0 }))
}

/// CCdCircleWind::EmitForce 1BA230: outside the radius (x²+z² against
/// +0x278²) the force is zero and no gdwFastRandomSeed draw is made; inside,
/// one draw scales falloff² / (falloff² + |local|²) times
/// (+0x270 + +0x274 * unit) along the latched direction.
#[test]
fn circle_wind_draws_only_inside_its_radius() {
    let wind = ForceEmitter::Circle(CircleWind {
        inverse: identity(),
        direction: [0.0, -1.0, 0.0],
        magnitude: 2.0,
        randomness: 0.0,
        radius: 1.0,
        falloff: 1.0,
        exclusion_mask: 0,
    });
    let mut random = ParticleRandom::new(7, 1);
    assert_eq!(wind.force([3.0, 0.0, 0.0], 0, &mut random), [0.0; 3]);
    assert_eq!(random.counts().fast, 0);
    // |local|² = 1: 1 / (1 + 1) * 2 = 1.
    assert_eq!(
        wind.force([0.0, 1.0, 0.0], 0, &mut random),
        [0.0, -1.0, 0.0]
    );
    assert_eq!(random.counts().fast, 1);
}

/// CCdOmniWind::EmitForce 1BA0C0: a negative radius turns (x, z) to (-z, x)
/// before the radial force; one draw either way.
#[test]
fn omni_wind_swirls_for_a_negative_radius() {
    let wind = ForceEmitter::Omni(OmniWind {
        position: [0.0; 3],
        magnitude: 2.0,
        randomness: 0.0,
        radius: -1.0,
        exclusion_mask: 0,
    });
    let mut random = ParticleRandom::new(7, 1);
    // d = (1,0,0) → (0,0,1); |d| = 1; r²/(1+r²) = 0.5; strength 2.
    assert_eq!(wind.force([1.0, 0.0, 0.0], 0, &mut random), [0.0, 0.0, 1.0]);
    assert_eq!(random.counts().fast, 1);
}

/// CCdCircleWind::Run 1B9890 calls MakeMatrix first, which clears `+0x20E`
/// bit 3 whenever it rebuilds the world (1CEB90..1CEBE4), so the inverse
/// and direction follow a moved node.
#[test]
fn a_circle_wind_follows_its_moved_node() {
    let mut state = ForceEmitterState::new(ForceEmitterNode {
        node: 0,
        name: [0; 16],
        parameters: ForceEmitterParameters::Circle {
            magnitude: 1.0,
            randomness: 0.0,
            radius: 1.0,
            falloff: 1.0,
        },
    });
    let mut moved = identity();
    moved[0][3] = 5.0;
    let Some(ForceEmitter::Circle(first)) = state.run(Some(&identity())) else {
        panic!("circle wind");
    };
    let Some(ForceEmitter::Circle(second)) = state.run(Some(&moved)) else {
        panic!("circle wind");
    };
    assert_eq!(first.inverse[0][3], 0.0);
    assert_eq!(second.inverse[0][3], -5.0);
    // No world this Run: the last one stands.
    let Some(ForceEmitter::Circle(third)) = state.run(None) else {
        panic!("circle wind");
    };
    assert_eq!(third.inverse, second.inverse);
}
