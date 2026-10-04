use crate::{
    accuracy::AccuracyPolicy,
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{CameraCommand, EngineRequest, RequestOrigin},
    },
    particles::random::FastRandom,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::io;

struct Assets;
impl EventAssets for Assets {}

fn world() -> World {
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..PlaybackPolicy::default()
        },
    );
    world
        .camera_system
        .system
        .set_camera_position([0.0, -100.0, -300.0]);
    world
        .camera_system
        .system
        .set_target_position([0.0, 0.0, 0.0]);
    world
}

fn command(world: &mut World, opcode: u8, argument: u8, words: &[u32]) -> io::Result<()> {
    world.execute(
        &mut Assets,
        EngineRequest::Camera(CameraCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 2,
                script: 1,
            },
            command: DecodedCommand {
                offset: 0x58,
                header: u32::from(opcode)
                    | ((words.len() as u32) << 8)
                    | (u32::from(argument) << 16),
                opcode,
                argument,
                keep_going: false,
                operand_count: words.len() as u8,
                operands: words.to_vec(),
            },
        }),
    )
}

#[test]
fn strict_authored_flee_vibration_moves_both_pivots_and_clear_is_selective() -> io::Result<()> {
    let words = [0x102, 5, 0x3fc9_0fdb, 0, 0x4248_0000, 0, 0, 0];
    let mut world = world();
    let pristine = world.seeded_digest(String::new());
    command(&mut world, 0x57, 0, &words)?;
    assert_eq!(world.seeded_digest(String::new()), pristine);
    command(&mut world, 0x57, 3, &words)?;
    assert_ne!(
        world.seeded_digest(String::new()),
        pristine,
        "pending vibrations belong to replay state before first Run"
    );
    world.run_camera(&mut Assets, 1.0)?;
    let frame = world.camera_system.frame.unwrap();
    assert!((frame.eye[1] + 50.0).abs() < 0.001);
    assert!((frame.target[1] - 50.0).abs() < 0.001);
    assert_eq!(
        world.camera_system.system.camera().pivot,
        world.camera_system.system.target().pivot
    );
    command(&mut world, 0x58, 1, &[])?;
    assert_eq!(
        world.camera_system.system.camera().pivot,
        [0.0, 0.0, 0.0, 1.0]
    );
    assert_ne!(world.camera_system.system.target().pivot[1], 0.0);
    command(&mut world, 0x58, 2, &[])?;
    world.run_camera(&mut Assets, 1.0)?;
    assert_eq!(
        world.camera_system.frame.unwrap().eye,
        [0.0, -100.0, -300.0]
    );
    assert_eq!(world.camera_system.frame.unwrap().target, [0.0; 3]);
    assert!(
        world
            .diagnostics
            .iter()
            .all(|row| !row.message.contains("CB02")
                && !row.message.contains("VibrationNoiseSeedRequired")
                && !row.message.contains("PivotCompositionUnverified"))
    );
    Ok(())
}

#[test]
fn pending_vibration_lists_and_shared_fast_random_replay_from_checkpoint() -> io::Result<()> {
    let mut world = world();
    world
        .particles
        .random_mut()
        .set_fast_state(FastRandom::from_seed(17));
    let words = [
        0x281,
        0,
        0x3e80_0000,
        0,
        0x4120_0000,
        0,
        0x3f80_0000,
        0x3f80_0000,
    ];
    command(&mut world, 0x57, 3, &words)?;
    let one = world.seeded_digest(String::new());
    command(&mut world, 0x57, 1, &words)?;
    assert_ne!(world.seeded_digest(String::new()), one);
    let checkpoint = WorldState::capture(&world);
    let particle_counts = world.particles.random().counts();
    let run = |world: &mut World| -> io::Result<Vec<(String, u32, [f32; 3], [f32; 3])>> {
        (0..12)
            .map(|_| {
                world.run_camera(&mut Assets, 1.0)?;
                let frame = world.camera_system.frame.unwrap();
                Ok((
                    world.seeded_digest(String::new()),
                    world.particles.random().parts().0.seed(),
                    frame.eye,
                    frame.target,
                ))
            })
            .collect()
    };
    let expected = run(&mut world)?;
    let mut noise = FastRandom::from_seed(17);
    for _ in 0..6 {
        noise.next_bits();
    }
    assert_eq!(
        expected[0].1,
        noise.seed(),
        "two camera vectors precede one target vector, two draws each"
    );
    assert_eq!(
        world.particles.random().counts(),
        particle_counts,
        "camera does not consume Knuth or particle draw credits"
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(run(&mut world)?, expected);
    Ok(())
}
