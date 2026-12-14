use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    particles::{ParticleTreeEmitter, math, parameters},
};

fn node(parent: i32, category: u8, kind: u8, position: [f32; 3], name: &[u8]) -> [u8; 160] {
    let mut bytes = [0; 160];
    bytes[..2].copy_from_slice(&160u16.to_le_bytes());
    bytes[2..4].copy_from_slice(&0x90u16.to_le_bytes());
    bytes[4..8].copy_from_slice(&parent.to_le_bytes());
    bytes[14] = category;
    bytes[15] = kind;
    for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
        bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    for (lane, value) in position.into_iter().enumerate() {
        bytes[0x34 + lane * 4..0x38 + lane * 4].copy_from_slice(&value.to_le_bytes());
    }
    for (slot, value) in bytes[0x90..0xa0].iter_mut().zip(name) {
        *slot = *value;
    }
    bytes
}

fn pack(flags: u16, follows: bool) -> io::Result<Arc<MapParticlePack>> {
    let mut emitter = node(1, 0, 10, [3.0, 4.0, 5.0], b"P_frame");
    emitter[0x10..0x14].copy_from_slice(&(u32::from(flags & 0x380) >> 3).to_le_bytes());
    // A nonzero pivot and nonuniform authored scale must remain in the fold.
    emitter[0x64..0x68].copy_from_slice(&1.5f32.to_le_bytes());
    emitter[0x44..0x48].copy_from_slice(&2.0f32.to_le_bytes());
    emitter[0x48..0x4c].copy_from_slice(&3.0f32.to_le_bytes());
    emitter[0x4c..0x50].copy_from_slice(&4.0f32.to_le_bytes());
    let nodes = [
        node(-1, 3, 6, [0.0; 3], b"Root"),
        node(0, 0, 6, [7.0, 8.0, 9.0], b"MoveBox"),
        emitter,
    ];
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&((32 + 160 * nodes.len() + 4 - 16) as u32).to_le_bytes());
    package.extend_from_slice(&[0; 8]);
    for word in [2u32, 1, nodes.len() as u32, 3] {
        package.extend_from_slice(&word.to_le_bytes());
    }
    for node in nodes {
        package.extend_from_slice(&node);
    }
    package.extend_from_slice(&1u32.to_le_bytes());
    let mut bytes = vec![0; parameters::PAYLOAD_BYTES];
    bytes[parameters::offsets::VERSION] = parameters::VERSION;
    bytes[parameters::offsets::CONNECTION] = 2;
    bytes[parameters::offsets::FOLLOW_NODE] = u8::from(follows);
    bytes[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&8u32.to_le_bytes());
    let mut p = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("frame fixture parameters refused"))?;
    p.rate = 0.0;
    p.rate_percent = 100.0;
    p.life = parameters::Life::Age;
    p.life_param = 10.0;
    Ok(Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 1663,
        source_address: "camera-frame-test".into(),
        content_digest: "camera-frame-test".into(),
        package: Arc::from(package),
        animation: None,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        tree: vec![ParticleTreeEmitter {
            node_index: 2,
            camera_frame_flags: flags,
            multipass: Default::default(),
            specified_camera: false,
            light_mask: 0,
            parameters: p,
            sequence: Vec::new(),
            loop_mode: lycoris_formats::fisp::LoopMode::Restart,
            mesh: None,
            emitter_matrix: math::IDENTITY,
            engine_matrix: math::IDENTITY,
            engine_inverse: math::IDENTITY,
        }],
        materials: vec![None],
        diagnostics: Vec::new(),
    }))
}

struct Source(Arc<MapParticlePack>);
impl EventAssets for Source {
    fn actor_particle_pack(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<MapParticlePack>>> {
        Ok(Some(Arc::clone(&self.0)))
    }
}

fn camera(world: crate::dynamics::Matrix) -> crate::camera_runtime::CameraFrame {
    crate::camera_runtime::CameraFrame {
        world,
        eye: [100.0, -200.0, 300.0],
        target: [0.0; 3],
        roll: 0.0,
        ratio_27c: 1.0,
        viewport_290: [0.0; 4],
        viewport_2a0: [0.0; 4],
        scale_254: 1.0,
        scale_258: 1.0,
        angle_260: 1.0,
        field_274: 1.0,
        flag_3dd: 0,
        shake_3f0: 0.0,
        shake_3f4: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        near_z: 1.0,
        centre_284: None,
        centre_288: None,
        depth_3cc: None,
        depth_3d0: None,
        context_3dc: None,
    }
}

fn fixture(flags: u16, follows: bool) -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        1152,
        0,
        crate::placement::character_file(1152, GameBuild::Usa),
        0,
    )?
    else {
        return Err(io::Error::other("frame fixture actor not created"));
    };
    let source = pack(flags, follows)?;
    world.install_actor_particle_tree(&mut Source(source), id, DiskIndex(1663), Some(1))?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.placement.position = crate::placement::Vector3::new(20.0, 30.0, 40.0);
    actor.placement.posture.yaw = -0.7;
    actor
        .billboards
        .compensate(crate::dynamics::root_quaternion([0.0, -0.7, 0.0]));
    world.camera_system.frame = Some(camera(crate::dynamics::root_matrix(
        [0.2, -0.4, 0.3],
        [100.0, -200.0, 300.0],
    )));
    Ok((world, id))
}

#[test]
fn particle_camera_locals_and_follow_engine_frame_replay_from_a_checkpoint() -> io::Result<()> {
    let (mut world, id) = fixture(0x180, true)?;
    world.run_actor_particle_camera_frames()?;
    world.actor_particle_frames();
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("particle-camera-checkpoint".into());
    world.camera_system.frame = Some(camera(crate::dynamics::root_matrix(
        [-0.1, 0.6, -0.2],
        [-7.0, -8.0, -9.0],
    )));
    world.run_actor_particle_camera_frames()?;
    world.actor_particle_frames();
    let expected = world.particles.engines[0].matrix;
    let expected_rotation = world.actors.get(id).unwrap().billboards.clone();
    saved.restore(&mut world)?;
    assert_eq!(
        world.seeded_digest("particle-camera-checkpoint".into()),
        digest
    );
    world.camera_system.frame = Some(camera(crate::dynamics::root_matrix(
        [-0.1, 0.6, -0.2],
        [-7.0, -8.0, -9.0],
    )));
    world.run_actor_particle_camera_frames()?;
    world.actor_particle_frames();
    assert_eq!(world.particles.engines[0].matrix, expected);
    assert_eq!(world.actors.get(id).unwrap().billboards, expected_rotation);
    Ok(())
}

#[test]
fn held_emitter_draws_before_scaling_elapsed_and_respects_freeze() -> io::Result<()> {
    let (mut world, _) = fixture(0, true)?;
    let mut assets = Source(pack(0, true)?);
    let mut random = crate::rng::EngineRandom::from_seed(23);
    let mut expected = random.clone();
    expected.draw_modulo(10000);
    let emitter = &mut world.particles.emitters[0];
    emitter.parameters.rate_percent = 50.;
    emitter.parameters.rate = 60.;
    emitter.accumulator = 0.25;
    let age = emitter.age;
    world.held_particle_tasks(&mut assets, 1., &mut random);
    assert_eq!(random.state(), expected.state());
    assert_eq!(world.particles.emitters[0].age, age);
    assert_eq!(world.particles.emitters[0].accumulator, 0.25);
    let gate = &mut world.particles.engines[0].clip_out;
    gate.freeze = true;
    gate.culled = true;
    gate.grace = 0.;
    world.held_particle_tasks(&mut assets, 1., &mut random);
    assert_eq!(random.state(), expected.state());
    Ok(())
}

#[test]
fn character_halt_reaches_the_model_particle_emitters_and_engines() -> io::Result<()> {
    // The character's halt flag reaches its named particles: the emitter and
    // its engine (run with a zero time step) take the masked byte.
    let (mut world, id) = fixture(0x100, true)?;
    world.set_all_character_halts(8, 8);
    assert_eq!(world.actors.get(id).unwrap().halt_mask, 8);
    assert_eq!(world.particles.emitters[0].halt_flags_4a0, 8);
    assert_eq!(world.particles.engines[0].halt_flags_b28, 8);
    // Popping the character halts restores the saved halt flags under mask 0xFF.
    world.restore_character_halts([0; crate::actors::ACTOR_SLOTS], 0xff);
    assert_eq!(world.actors.get(id).unwrap().halt_mask, 0);
    assert_eq!(world.particles.emitters[0].halt_flags_4a0, 0);
    assert_eq!(world.particles.engines[0].halt_flags_b28, 0);
    Ok(())
}
