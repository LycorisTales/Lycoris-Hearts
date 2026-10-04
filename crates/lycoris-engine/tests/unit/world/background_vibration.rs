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

#[test]
fn native_flee_setter_preserves_raw_latch_life_and_clear_waits_for_background_run() -> io::Result<()>
{
    let mut owner = BackgroundVibration::default();
    let map = resource(241, 1);
    owner.command(&command(&FLEE_WORDS))?;
    assert_eq!(owner.vector.mode, 2);
    assert_eq!(owner.vector.life.to_bits(), 1);
    let mut seed = 17;
    owner.run(map, RootPositionTarget::Node(0), 1.0, &mut seed)?;
    let before = owner.root(map).unwrap();
    assert_eq!(before.position[0], 0.0);
    assert_eq!(before.position[2], 0.0);
    assert!(before.position[1] > 4.9 && before.position[1] < 5.1);
    let phase = owner.vector.phase;
    owner.command(&command(&[0]))?;
    assert_eq!(owner.vector.life.to_bits(), 0);
    assert_eq!(owner.vector.output, [0.0; 4]);
    assert_eq!(owner.vector.phase, phase);
    assert_eq!(owner.root(map), Some(before));
    owner.run(map, RootPositionTarget::Node(0), 1.0, &mut seed)?;
    assert_eq!(owner.root(map).unwrap().position, [0.0; 3]);
    assert_eq!(seed, 17);
    Ok(())
}

#[test]
fn signed_zero_is_a_setter_and_truncated_setters_leave_the_previous_owner_intact() -> io::Result<()>
{
    let mut owner = BackgroundVibration::default();
    owner.command(&command(&FLEE_WORDS))?;
    let previous = owner;
    assert!(owner.command(&command(&[1, 2, 3])).is_err());
    assert_eq!(owner, previous);
    let mut words = FLEE_WORDS;
    words[0] = (-0.0_f32).to_bits();
    words[1] = 2;
    owner.command(&command(&words))?;
    assert_eq!(owner.vector.life.to_bits(), (-0.0_f32).to_bits());
    assert_eq!(owner.vector.mode, 0);
    assert_eq!(owner.vector.phase, 0.0);
    Ok(())
}

#[test]
fn swaps_keep_global_oscillator_and_allocation_owned_root_stores_but_release_retires_only_its_store()
-> io::Result<()> {
    let first = resource(241, 1);
    let second = resource(163, 2);
    let replacement = resource(241, 3);
    let mut owner = BackgroundVibration::default();
    owner.command(&command(&FLEE_WORDS))?;
    let mut seed = 17;
    owner.run(first, RootPositionTarget::Node(0), 1.0, &mut seed)?;
    let first_position = owner.root(first).unwrap();
    owner.run(second, RootPositionTarget::Node(2), 1.0, &mut seed)?;
    let phase = owner.vector.phase;
    owner.reconcile(&[Some(second), Some(first), None, None]);
    assert_eq!(owner.root(first), Some(first_position));
    owner.reconcile(&[Some(second), Some(replacement), None, None]);
    assert_eq!(owner.root(first), None);
    assert_eq!(owner.root(replacement), None);
    assert!(owner.root(second).is_some());
    assert_eq!(owner.vector.phase, phase);
    assert_eq!(owner.vector.life.to_bits(), 1);
    Ok(())
}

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

#[test]
fn installed_unknown_binding_refuses_before_oscillator_or_shared_random_mutation() -> io::Result<()>
{
    let mut world = world();
    world.map.animation.setting_map();
    let mut assets = Assets {
        target: None,
        queries: 0,
    };
    request(&mut world, &mut assets, &FLEE_WORDS)?;
    let before = world.seeded_digest(String::new());
    let seed = world.faces.fast_random_state().seed();
    let error = world.run_background(&mut assets, 1.0).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(world.faces.fast_random_state().seed(), seed);
    assert_eq!(world.seeded_digest(String::new()), before);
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
