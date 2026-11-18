use super::*;
use crate::{
    accuracy::AccuracyPolicy,
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    commands::request::{BackgroundCommand, EngineRequest, RequestOrigin},
    particles::random::FastRandom,
    world::{EventAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;

fn command(words: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0x34,
        header: 0x8000_004a | (words.len() as u32) << 8,
        opcode: 0x4a,
        argument: 0,
        keep_going: true,
        operand_count: words.len() as u8,
        operands: words.to_vec(),
    }
}

fn resource(map: u32, serial: u64) -> MapResource {
    MapResource {
        map,
        serial,
        disk: None,
    }
}

const FLEE_WORDS: [u32; 8] = [1, 0x202, 0x3f06_0a92, 0, 0x4120_0000, 0, 0, 0];

struct Assets {
    target: Option<RootPositionTarget>,
    queries: usize,
}
impl EventAssets for Assets {
    fn prepared_background_rbad(
        &mut self,
        _: u32,
    ) -> io::Result<Option<super::super::background_global::PreparedRbad>> {
        // This isolated oscillator fixture has a prepared static hierarchy
        // and no member1 RBAD or FogColor controller.
        Ok(Some(super::super::background_global::PreparedRbad::Absent))
    }
    fn sample_map_fog_colour_at_frame(&mut self, _: u32, _: f32) -> io::Result<Option<[f32; 3]>> {
        Ok(None)
    }
    fn background_root_position_target(
        &mut self,
        _: u32,
    ) -> io::Result<Option<RootPositionTarget>> {
        self.queries += 1;
        Ok(self.target)
    }
}

fn world() -> World {
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..Default::default()
        },
    );
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 241 } else { 0 },
        status: if index == 0 { 0x1040 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(resource(241, 1)),
    }));
    world.map.displayed = Some(241);
    world
}

fn request(world: &mut World, assets: &mut Assets, words: &[u32]) -> io::Result<()> {
    world.execute(
        assets,
        EngineRequest::Background(BackgroundCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 2,
                script: 1,
            },
            command: command(words),
        }),
    )
}

#[test]
fn strict_background_run_uses_settled_and_halt_gates_without_moving_camera() -> io::Result<()> {
    let mut world = world();
    let mut assets = Assets {
        target: Some(RootPositionTarget::Node(0)),
        queries: 0,
    };
    request(&mut world, &mut assets, &FLEE_WORDS)?;
    let vector = world.map.background_vibration.vector;
    world.run_background(&mut assets, 1.0)?;
    assert_eq!(world.map.background_vibration.vector, vector);
    assert_eq!(assets.queries, 0);
    world.map.animation.setting_map();
    world.map.animation.set_halt(0x08, 0x08);
    world.run_background(&mut assets, 1.0)?;
    assert_eq!(world.map.background_vibration.vector, vector);
    assert_eq!(assets.queries, 0);
    world.map.animation.set_halt(0, 0xff);
    let camera = world.camera_system.system.camera().clone();
    world.run_background(&mut assets, 1.0)?;
    assert_eq!(assets.queries, 1);
    assert!(world.map.root_position_before_animation().unwrap().position[1] > 4.9);
    assert_eq!(world.camera_system.system.camera(), camera);
    assert_eq!(world.map.animation.evaluated_frame(), Some(0.0));
    request(&mut world, &mut assets, &[0])?;
    let root = world.map.root_position_before_animation();
    world.map.animation.set_halt(0x10, 0x10);
    world.run_background(&mut assets, 1.0)?;
    assert_eq!(world.map.root_position_before_animation(), root);
    world.map.animation.set_halt(0, 0xff);
    world.run_background(&mut assets, 1.0)?;
    assert_eq!(
        world.map.root_position_before_animation().unwrap().position,
        [0.0; 3]
    );
    Ok(())
}

/// The background's colour rates hold while the map is unsettled or halted,
/// as its animation clock does, and move once it runs.
#[test]
fn background_rates_wait_for_a_settled_unhalted_map() -> io::Result<()> {
    let mut world = world();
    let mut assets = Assets {
        target: None,
        queries: 0,
    };
    assert!(
        world
            .map
            .auto_rate
            .play_colour_rate(0x0e, 1, 12.0, None, [0.25, 0.5, 0.75])
    );
    let mut reference = world.map.auto_rate.clone();
    world.run_background(&mut assets, 1.0)?;
    assert_eq!(world.map.auto_rate, reference, "unsettled");
    world.map.animation.setting_map();
    world.map.animation.set_halt(0x10, 0x10);
    world.run_background(&mut assets, 1.0)?;
    assert_eq!(world.map.auto_rate, reference, "halted");
    world.map.animation.set_halt(0, 0xff);
    world.run_background(&mut assets, 1.0)?;
    reference.run(1.0);
    assert_eq!(world.map.auto_rate, reference, "running");
    world.run_background(&mut assets, 1.0)?;
    assert_ne!(world.map.auto_rate.colour_rate_product(), [1.0; 4]);
    Ok(())
}

#[test]
fn background_and_camera_use_one_fast_random_stream_and_checkpoint_future() -> io::Result<()> {
    let mut world = world();
    world.map.animation.setting_map();
    world.faces.set_fast_random_state(FastRandom::from_seed(17));
    world
        .particles
        .random_mut()
        .set_fast_state(FastRandom::from_seed(17));
    let mut assets = Assets {
        target: Some(RootPositionTarget::Node(0)),
        queries: 0,
    };
    world.attach_background_global_primary(&mut assets, false)?;
    let words = [
        1,
        0x201,
        0x3e80_0000,
        0,
        0x4120_0000,
        0,
        0x3f80_0000,
        0x3f80_0000,
    ];
    request(&mut world, &mut assets, &words)?;
    world.run_background(&mut assets, 1.0)?;
    let mut expected = FastRandom::from_seed(17);
    expected.next_bits();
    expected.next_bits();
    assert_eq!(world.faces.fast_random_state().seed(), expected.seed());
    assert_eq!(world.particles.random().parts().0.seed(), expected.seed());
    let checkpoint = WorldState::capture(&world);
    let run = |world: &mut World, assets: &mut Assets| -> io::Result<Vec<_>> {
        (0..8)
            .map(|_| {
                world.run_background(assets, 1.0)?;
                world.run_camera(assets, 1.0)?;
                Ok((
                    world.seeded_digest(String::new()),
                    world.map.root_position_before_animation(),
                    world.faces.fast_random_state().seed(),
                ))
            })
            .collect()
    };
    let future = run(&mut world, &mut assets)?;
    checkpoint.restore(&mut world)?;
    assert_eq!(run(&mut world, &mut assets)?, future);
    Ok(())
}
