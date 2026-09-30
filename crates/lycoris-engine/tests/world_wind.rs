use lycoris_engine::{
    dynamics::{
        self, NodeChannels, Rig, Skeleton, Tick,
        tables::{JointSpec, ManagerSpec},
    },
    particles::random::ParticleRandom,
    world::world_wind::WorldWind,
};
use std::io;

fn rig(mass: f32, fixed: bool) -> io::Result<Rig> {
    let skeleton = Skeleton::new(
        &[NodeChannels {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            pivot: dynamics::IDENTITY,
            runtime_root: false,
        }],
        &[None],
        dynamics::IDENTITY,
    )?;
    Rig::new(
        vec![ManagerSpec {
            node: 0,
            blend: 0.,
            force: [0.; 3],
            joints: vec![JointSpec {
                node: 0,
                constraint: None,
                mass,
                radius: 0.,
                motion_rate: 0.,
                drag: 0.,
                rest_rate: 0.,
                fixed,
                flags: 0,
                link_count: 0,
            }],
            links: Vec::new(),
            collisions: Vec::new(),
            constraints: Vec::new(),
            ik_after_collision: false,
            root: None,
        }],
        skeleton,
        None,
    )
}
#[test]
fn dynamics_001ce048_scales_wind_by_positive_mass_and_visits_fixed_joints() -> io::Result<()> {
    let winds = [WorldWind {
        node: 0,
        magnitude: 120.,
        randomness: 0.,
        direction: [1., 0., 0.],
        exclusion_mask: 0,
    }];
    for (mass, fixed, want) in [
        (2., false, 1.),
        (0., false, 2.),
        (-1., false, 2.),
        (2., true, 1.),
    ] {
        let mut rig = rig(mass, fixed)?;
        let mut random = ParticleRandom::new(13, 0);
        rig.advance_with_world_wind(Tick::default(), &winds, &mut random);
        assert_eq!(
            rig.joint_position(0, 0),
            Some([want, 0., 0.]),
            "mass{mass} fixed{fixed}"
        );
        // EmitForce0x001CC730 advances even when random range is zero.
        let mut expected = ParticleRandom::new(13, 0);
        expected.unit();
        assert_eq!(random.parts().0.seed(), expected.parts().0.seed());
        let seed = random.parts().0.seed();
        rig.advance_with_world_wind(Tick::default(), &winds, &mut random);
        assert_eq!(
            random.parts().0.seed(),
            seed,
            "same tick must not step twice"
        );
    }
    Ok(())
}
#[test]
fn dynamics_001cdfd8_checkpointed_rig_and_shared_rng_replay_the_same_wind() -> io::Result<()> {
    let winds = [
        WorldWind {
            node: 0,
            magnitude: 10.,
            randomness: 3.,
            direction: [1., 2., 3.],
            exclusion_mask: 0,
        },
        WorldWind {
            node: 1,
            magnitude: 20.,
            randomness: 4.,
            direction: [-1., 0., 1.],
            exclusion_mask: 0,
        },
    ];
    let mut rig = rig(1., false)?;
    let mut random = ParticleRandom::new(9, 0);
    rig.advance_with_world_wind(
        Tick {
            tick: 1,
            ..Default::default()
        },
        &winds,
        &mut random,
    );
    let checkpoint = (rig.clone(), random.clone());
    rig.advance_with_world_wind(
        Tick {
            tick: 2,
            ..Default::default()
        },
        &winds,
        &mut random,
    );
    let expected = (rig.joint_position(0, 0), random.parts().0.seed());
    let (mut rig, mut random) = checkpoint;
    rig.advance_with_world_wind(
        Tick {
            tick: 2,
            ..Default::default()
        },
        &winds,
        &mut random,
    );
    assert_eq!(
        (rig.joint_position(0, 0), random.parts().0.seed()),
        expected
    );
    Ok(())
}

#[test]
fn dynamics_001cdf80_empty_force_list_preserves_existing_solver_and_random_stream() -> io::Result<()>
{
    let mut baseline = rig(1., false)?;
    let mut live = baseline.clone();
    let mut random = ParticleRandom::new(13, 0);
    let initial = random.parts();
    for tick in 1..=4 {
        let tick = Tick {
            tick,
            ..Default::default()
        };
        baseline.advance(tick);
        live.advance_with_world_wind(tick, &[], &mut random);
        assert_eq!(baseline.joint_position(0, 0), live.joint_position(0, 0));
        assert_eq!(baseline.outputs(), live.outputs());
    }
    assert_eq!(random.parts(), initial);
    Ok(())
}
