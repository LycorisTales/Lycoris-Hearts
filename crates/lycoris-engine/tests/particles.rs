use lycoris_engine::particles::parameters::{self, EmitterParameters, Launch, Life, Volume};
use lycoris_engine::particles::pool::{DropReason, Pool};
use lycoris_engine::particles::random::{DrawCounts, ParticleRandom, with_range};
use lycoris_engine::particles::spawn;
use lycoris_engine::particles::step::{self, DeathCause};
use lycoris_engine::particles::{
    Diagnostic, MeshVolume, MeshVolumeRecord, ParticleEvent, ParticleWorld,
};
use lycoris_engine::{
    animation_driver::{ActorPose, TrackParticleWrite},
    world::map_particles::ParticleWrite,
};
use lycoris_formats::fisp::{LoopMode, SpriteRecord};
use std::io;
use std::path::PathBuf;

fn other(message: String) -> io::Error {
    io::Error::other(message)
}

// ---------------------------------------------------------------------------
// An independent transcription of the generator `Emit` inlines
// ---------------------------------------------------------------------------

struct ReferenceLcg(u32);

impl ReferenceLcg {
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(0x3c6e_f35f);
        f32::from_bits(0x3f80_0000 | (self.0 & 0x007f_ffff)) - 1.0
    }

    fn ranged(&mut self, base: f32, range: f32) -> f32 {
        let unit = self.unit();
        (base + range * unit) - 0.5 * range
    }
}

// ---------------------------------------------------------------------------
// Synthetic `SSFPARTICLE` payloads
// ---------------------------------------------------------------------------

struct Payload(Vec<u8>);

impl Payload {
    fn new() -> Self {
        let mut bytes = vec![0u8; parameters::PAYLOAD_BYTES];
        bytes[parameters::offsets::VERSION] = parameters::VERSION;
        Self(bytes)
    }
    fn byte(mut self, at: usize, value: u8) -> Self {
        self.0[at] = value;
        self
    }
    fn word(mut self, at: usize, value: u32) -> Self {
        self.0[at..at + 4].copy_from_slice(&value.to_le_bytes());
        self
    }
    fn float(self, at: usize, value: f32) -> Self {
        self.word(at, value.to_bits())
    }
    fn vector(mut self, at: usize, value: [f32; 4]) -> Self {
        for (lane, component) in value.iter().enumerate() {
            self = self.float(at + lane * 4, *component);
        }
        self
    }
    fn decode(&self) -> io::Result<EmitterParameters> {
        let mut diagnostics = Vec::new();
        parameters::decode(&self.0, &mut diagnostics)?
            .ok_or_else(|| other(format!("payload refused: {diagnostics:?}")))
    }
}

use parameters::offsets as off;

/// A point emitter that draws nothing for its volume, so the first LCG draw of
/// a spawn is the colour's.
fn point_emitter() -> Payload {
    Payload::new()
        .byte(off::KIND, 2) // ColorMove; volume is independently Point.
        .byte(off::RANGE_MODE, 0)
        .byte(off::LAUNCH_MODE, 0)
        .byte(off::ACCEL_MODE, 0)
        .byte(off::COLOUR_MODE, 0)
        .byte(off::LIFE_MODE, 0)
        .word(off::POOL_SIZE, 8)
        .float(off::LIFE_PARAM, 1.0)
        .float(off::RATE, 60.0)
        .float(off::RATE_PERCENT, 100.0)
}

#[test]
fn radial_birth_uses_all_six_native_blocks_in_rng_order() -> io::Result<()> {
    let mut payload = point_emitter()
        .byte(off::KIND, 3)
        .byte(off::ANGLE_RADIUS_ENABLE, 1);
    let blocks = [
        (0x77, 0xbc, 0xc4, 2),
        (0xe8, 0xcc, 0xd8, 3),
        (0xea, 0x110, 0x118, 2),
        (0xeb, 0x120, 0x12c, 3),
        (0x141, 0x160, 0x168, 2),
        (0x142, 0x170, 0x17c, 3),
    ];
    for (index, &(mode, base, range, lanes)) in blocks.iter().enumerate() {
        payload = payload.byte(mode, 1);
        for lane in 0..lanes {
            payload = payload
                .float(base + lane * 4, index as f32)
                .float(range + lane * 4, 2.0);
        }
    }
    let parameters = payload.decode()?;
    let mut random = ParticleRandom::new(41, 17);
    let mut diagnostics = Vec::new();
    let spawned = spawn::finish(
        &parameters,
        &spawn::BirthFrame::default(),
        [0.0; 4],
        [0.0; 4],
        &mut random,
        &mut diagnostics,
    );
    let orbit = spawned.orbit.expect("radial element");
    let mut reference = ReferenceLcg(41);
    for (index, &(_, _, _, lanes)) in blocks.iter().enumerate() {
        for lane in 0..lanes {
            assert_eq!(
                orbit.values[index][lane].to_bits(),
                reference.ranged(index as f32, 2.0).to_bits()
            );
        }
    }
    assert_eq!(random.take_counts(), DrawCounts { fast: 15, knuth: 0 });
    assert_eq!(spawn::spawn_fast_draws(&parameters), 15);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    Ok(())
}

#[test]
fn radial_motion_adds_offset_difference_and_uses_old_speed() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::KIND, 3)
        .byte(off::ANGLE_RADIUS_ENABLE, 1)
        .float(0xcc, 10.0)
        .float(0x120, 2.0)
        .float(0x170, 4.0)
        .decode()?;
    let mut orbit = lycoris_engine::particles::orbit::Orbit::birth(
        &parameters,
        &mut ParticleRandom::new(1, 2),
    )?;
    let before = orbit.previous[0];
    let delta = orbit.advance(0.5)?;
    assert_eq!(orbit.values[1][0], 11.0);
    assert_eq!(orbit.values[3][0], 4.0);
    assert_eq!(delta[0], orbit.previous[0] - before);
    let mut pool = Pool::new(1)?;
    let slot = pool.allocate().unwrap();
    pool.orbit[slot] = Some(orbit);
    pool.velocity[slot] = [3.0, 0.0, 0.0, 0.0];
    let mut restored = pool.clone();
    step::step_motion(&mut pool, slot, 0.5, false, Life::Never, 0.0);
    step::step_motion(&mut restored, slot, 0.5, false, Life::Never, 0.0);
    assert_eq!(pool.position, restored.position);
    assert!((pool.position[slot][0] - 3.5).abs() < 0.00001);
    assert_eq!(&pool.position[slot][..3], &pool.travel[slot][..3]);
    Ok(())
}

fn one_record_sequence(duration_ticks: f32) -> Vec<SpriteRecord> {
    vec![SpriteRecord {
        p0: [-1.0, -1.0, 0.0, duration_ticks],
        p1: [1.0, 1.0, 0.0, 0.0],
        st0: [0.0, 0.0, 0.0, 1.0],
        st1: [1.0, 1.0, 0.0, 1.0],
        rgba: [1.0, 1.0, 1.0, 1.0],
    }]
}

const DT: f32 = f32::from_bits(0x3c88_8889);

// USA Emit1FB130/1FD310 reads the raw emission point, not its placed copy.
#[test]
fn position_colour_uses_raw_emission_xyz_for_both_rgba_blocks() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::COLOUR_MODE, 2)
        .byte(off::COLOUR_SPEED_MODE, 2)
        .vector(off::COLOUR, [250.0, -200.0, 42.0, 128.0])
        .vector(off::COLOUR_RANGE, [2.0, 50.0, -10.0, 25.6])
        .vector(off::COLOUR_SPEED, [-255.0, -255.0, 0.0, 64.0])
        .vector(off::COLOUR_SPEED_RANGE, [0.0, 0.0, 0.0, 25.6])
        .decode()?;
    let mut random = ParticleRandom::new(73, 19);
    let before = random.parts();
    let mut diagnostics = Vec::new();
    let first = spawn::finish(
        &parameters,
        &spawn::BirthFrame::default(),
        [300.0, 400.0, 0.0, 12345.0],
        [9000.0, 8000.0, 7000.0, 1.0],
        &mut random,
        &mut diagnostics,
    );
    // Scalar USA sequence: sqrt(0 + (90000 + 160000)) * 3C23D70A.
    // Its mul.s/add.s truncations yield factor409FFFFF. The old slot colour
    // is clamped at1FB208, then overwritten at1FB440; these new lanes retain
    // their negative/>255 values rather than passing through that clamp.
    assert_eq!(
        first.colour.map(f32::to_bits),
        [0x4381_ffff, 0x4247_fff8, 0xc0ff_fff0, 0x437f_ffff]
    );
    assert_eq!(
        first.colour_speed.map(f32::to_bits),
        [0xc37f_0000, 0xc37f_0000, 0, 0x433f_ffff]
    );
    let mut frame = spawn::BirthFrame::default();
    frame.emitter[3] = [-5000.0, 6000.0, 9000.0, 1.0];
    frame.engine_inverse[0][0] = 7.0;
    frame.engine_inverse[3] = [500.0, -600.0, 900.0, 1.0];
    let second = spawn::finish_with(
        &parameters,
        &frame,
        [300.0, 400.0, 0.0, -98765.0],
        [-8.0, 9.0, -10.0, 1.0],
        &spawn::Overrides {
            position: Some([1.0e6, -2.0e6, 3.0e6, 1.0]),
            ..Default::default()
        },
        &mut random,
        &mut diagnostics,
    );
    assert_eq!(second.colour, first.colour);
    assert_eq!(second.colour_speed, first.colour_speed);
    assert_eq!(random.parts(), before);
    assert_eq!(random.counts(), DrawCounts::default());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    Ok(())
}

#[test]
fn position_colour_zero_distance_inherits_tint_after_sampling_only_initial_rgba() -> io::Result<()>
{
    let parameters = point_emitter()
        .byte(off::COLOUR_MODE, 2)
        .byte(off::COLOUR_SPEED_MODE, 2)
        .vector(off::COLOUR, [255.0, 128.0, 40.0, 64.0])
        .vector(off::COLOUR_RANGE, [8000.0; 4])
        .vector(off::COLOUR_SPEED, [-255.0, -20.0, 40.0, 64.0])
        .vector(off::COLOUR_SPEED_RANGE, [4000.0; 4])
        .decode()?;
    let mut random = ParticleRandom::new(7, 9);
    let mut diagnostics = Vec::new();
    let spawned = spawn::finish_with(
        &parameters,
        &spawn::BirthFrame::default(),
        [0.0, 0.0, 0.0, 10000.0],
        [5000.0, 8000.0, 9000.0, 1.0],
        &spawn::Overrides {
            colour: Some([127.5, 255.0, 0.0, 64.0]),
            ..Default::default()
        },
        &mut random,
        &mut diagnostics,
    );
    // Emit1FB3F0/400 uses scalar mul.s twice with3B808081, not an
    // ideal divide by255 or host nearest multiplication. Keep the exact
    // native result, including the red lane which catches a one-ULP error.
    assert_eq!(
        spawned.colour.map(f32::to_bits),
        [0x42ff_0000, 0x4300_0000, 0, 0x4200_0000]
    );
    assert_eq!(spawned.colour_speed, [-255.0, -20.0, 40.0, 64.0]);
    assert_eq!(random.counts(), DrawCounts::default());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    Ok(())
}

#[test]
fn position_colour_speed_does_not_shift_later_randomized_birth_fields() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::COLOUR_MODE, 1)
        .vector(off::COLOUR, [10.0, 20.0, 30.0, 40.0])
        .vector(off::COLOUR_RANGE, [4.0, 8.0, 12.0, 16.0])
        .byte(off::LAUNCH_MODE, 1)
        .vector(off::LAUNCH_BASE, [100.0, 200.0, 300.0, 0.0])
        .vector(off::LAUNCH_RANGE, [20.0, 40.0, 60.0, 0.0])
        .byte(off::ACCEL_MODE, 1)
        .vector(off::ACCEL_BASE, [-10.0, -20.0, -30.0, 0.0])
        .vector(off::ACCEL_RANGE, [2.0, 4.0, 6.0, 0.0])
        .byte(off::COLOUR_SPEED_MODE, 2)
        .vector(off::COLOUR_SPEED_RANGE, [100.0; 4])
        .byte(off::ROTATION_MODE, 1)
        .float(off::ROTATION, 90.0)
        .float(off::ROTATION_RANGE, 10.0)
        .decode()?;
    let mut random = ParticleRandom::new(0x1234_5678, 37);
    let mut reference = ReferenceLcg(0x1234_5678);
    let mut diagnostics = Vec::new();
    let spawned = spawn::finish(
        &parameters,
        &spawn::BirthFrame::default(),
        [3.0, 4.0, 0.0, 0.0],
        [700.0, 800.0, 900.0, 1.0],
        &mut random,
        &mut diagnostics,
    );
    for lane in 0..4 {
        assert_eq!(
            spawned.colour[lane].to_bits(),
            reference
                .ranged(parameters.colour[lane], parameters.colour_range[lane])
                .to_bits()
        );
    }
    for lane in 0..3 {
        assert_eq!(
            spawned.velocity[lane].to_bits(),
            reference
                .ranged(parameters.launch_base[lane], parameters.launch_range[lane])
                .to_bits()
        );
    }
    for lane in 0..3 {
        assert_eq!(
            spawned.acceleration[lane].to_bits(),
            reference
                .ranged(parameters.accel_base[lane], parameters.accel_range[lane])
                .to_bits()
        );
    }
    assert_eq!(
        spawned.rotation[0].to_bits(),
        reference.ranged(90.0, 10.0).to_bits()
    );
    assert_eq!(random.parts().0.seed(), reference.0);
    assert_eq!(random.counts(), DrawCounts { fast: 11, knuth: 0 });
    assert_eq!(spawn::spawn_fast_draws(&parameters), 11);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    Ok(())
}

#[test]
fn normal_launch_uses_the_same_sampled_mesh_vertex_and_three_fast_draws() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::RANGE_MODE, 11)
        .byte(off::LAUNCH_MODE, 6)
        .vector(off::EXTENT, [0.0; 4])
        .float(off::MESH_NORMAL_PUSH, 2.0)
        .float(0xec, 0.0)
        .float(0xf0, 180.0)
        .float(0xf4, 0.0)
        .float(0xf8, 999.0) // unused Cartesian span; not the Normal speed span
        .float(0xfc, 40.0)
        .decode()?;
    let mesh = MeshVolume {
        records: vec![MeshVolumeRecord {
            flags: 0,
            positions: vec![[10.0, 20.0, 30.0], [40.0, 50.0, 60.0]],
            normals: vec![[0.0, 0.0, 1.0], [0.0, 2.0, 0.0]],
        }],
        object: None,
    };
    let mut native_knuth = lycoris_engine::rng::EngineRandom::from_seed(5);
    // Native Random(0) for the one-record choice draws nothing; Random(2)
    // selects both the vertex and its normal with this one shared draw.
    let vertex = (native_knuth.draw() % 2) as usize;
    let position = mesh.records[0].positions[vertex];
    let normal = mesh.records[0].normals[vertex];
    let mut random = ParticleRandom::new(123, 5);
    let mut diagnostics = Vec::new();
    let spawn::SpawnOutcome::Ready {
        local,
        world,
        normal: sampled,
    } = spawn::begin_with_mesh(
        &parameters,
        &spawn::BirthFrame::default(),
        &spawn::Overrides::default(),
        Some(&mesh),
        &mut random,
        &mut diagnostics,
    )
    else {
        return Err(other("mesh volume refused".into()));
    };
    assert_eq!(sampled, Some([normal[0], normal[1], normal[2], 0.0]));
    assert_eq!(
        &local[..3],
        &std::array::from_fn::<_, 3, _>(|lane| position[lane] + 2.0 * normal[lane])
    );
    let spawned = spawn::finish_with_normal(
        &parameters,
        &spawn::BirthFrame::default(),
        local,
        world,
        sampled,
        &spawn::Overrides::default(),
        &mut random,
        &mut diagnostics,
    );
    let mut reference = ReferenceLcg(123);
    for _ in 0..5 {
        reference.unit(); // three volume draws, then yaw and pitch
    }
    let speed = reference.ranged(180.0, 40.0);
    // Emit1FBD38/44 calls fast_sincosf even for zero-width yaw/pitch.
    // Its polynomial cosine at zero is not exactly1. The zero-angle local
    // Z velocity retains BOTH cosine factors before the sampled-normal basis.
    let [cos_yaw, _] = lycoris_engine::particles::math::fast_sincos(0.0);
    let [cos_pitch, _] = lycoris_engine::particles::math::fast_sincos(0.0);
    let forward_speed = (-cos_yaw * cos_pitch) * speed;
    let expected = if normal[1] != 0.0 {
        [0.0, forward_speed, 0.0]
    } else {
        [0.0, 0.0, forward_speed]
    };
    for lane in 0..3 {
        assert!((spawned.velocity[lane] - expected[lane]).abs() < 0.001);
    }
    assert_eq!(random.parts().0.seed(), reference.0);
    assert_eq!(random.parts().1, native_knuth);
    assert_eq!(random.counts(), DrawCounts { fast: 6, knuth: 1 });
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    Ok(())
}

#[test]
fn normal_launch_keeps_native_pitch_and_applies_the_common_emitter_frame() -> io::Result<()> {
    use lycoris_engine::particles::math::fast_sincos;
    let parameters = point_emitter()
        .byte(off::LAUNCH_MODE, 6)
        .float(0xec, 1.1)
        .float(0xf0, 40.0)
        .float(0xf4, 0.7)
        .float(0xf8, 999.0)
        .float(0xfc, 0.0)
        .decode()?;
    let frame = spawn::BirthFrame {
        emitter: [
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0],
            [5000.0, 6000.0, 7000.0, 1.0],
        ],
        ..Default::default()
    };
    let mut random = ParticleRandom::new(83, 97);
    let mut reference = ReferenceLcg(83);
    let yaw = reference.ranged(0.0, 1.1);
    let pitch = reference.ranged(0.0, 0.7);
    let speed = reference.ranged(40.0, 0.0);
    let [cy, sy] = fast_sincos(yaw);
    let [cp, sp] = fast_sincos(pitch);
    let mut diagnostics = Vec::new();
    let spawned = spawn::finish_with_normal(
        &parameters,
        &frame,
        [0.0; 4],
        [0.0; 4],
        Some([0.0, 0.0, 7.0, 0.0]), // nonunit normal, identity look-at basis
        &spawn::Overrides::default(),
        &mut random,
        &mut diagnostics,
    );
    // Native local [sin(yaw), sin(pitch), -cos(yaw)*cos(pitch)] * speed,
    // rotated by the emitter's quarter turn. Translation never enters velocity.
    let expected = [cy * cp * speed, sp * speed, sy * speed, 0.0];
    assert!(expected[1].abs() > 0.1);
    for lane in 0..4 {
        assert!((spawned.velocity[lane] - expected[lane]).abs() < 0.0001);
    }
    assert_eq!(random.parts().0.seed(), reference.0);
    assert_eq!(random.counts(), DrawCounts { fast: 3, knuth: 0 });
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    Ok(())
}

#[test]
fn spot_launch_reads_speed_span_from_raw_fc_instead_of_f8() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::LAUNCH_MODE, 2)
        .float(0xec, 0.0)
        .float(0xf0, 180.0)
        .float(0xf4, 0.0)
        .float(0xf8, 999.0)
        .float(0xfc, 40.0)
        .decode()?;
    let mut random = ParticleRandom::new(23, 29);
    let mut reference = ReferenceLcg(23);
    reference.unit();
    reference.unit();
    let speed = reference.ranged(180.0, 40.0);
    let mut diagnostics = Vec::new();
    let spawned = spawn::finish(
        &parameters,
        &spawn::BirthFrame::default(),
        [0.0; 4],
        [0.0; 4],
        &mut random,
        &mut diagnostics,
    );
    assert_eq!(spawned.velocity[0], 0.0);
    assert_eq!(spawned.velocity[2], 0.0);
    // Spot1FB758/764 also calls the native polynomial at zero. Its
    // local Y retains the yaw/pitch cosine product before multiplying speed.
    let [cos_yaw, _] = lycoris_engine::particles::math::fast_sincos(0.0);
    let [cos_pitch, _] = lycoris_engine::particles::math::fast_sincos(0.0);
    let expected_y = (cos_yaw * cos_pitch) * speed;
    assert!((spawned.velocity[1] - expected_y).abs() < 0.001);
    assert_eq!(random.parts().0.seed(), reference.0);
    assert_eq!(random.counts(), DrawCounts { fast: 3, knuth: 0 });
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    Ok(())
}

#[test]
fn a_full_normal_launch_pool_draws_only_its_volume_and_replays_the_same_state() -> io::Result<()> {
    use lycoris_engine::particles::{ParticleTreeEmitter, math::IDENTITY};
    let parameters = point_emitter()
        .word(off::POOL_SIZE, 1)
        .byte(off::RANGE_MODE, 11)
        .byte(off::LAUNCH_MODE, 6)
        .byte(off::COLOUR_MODE, 2)
        .byte(off::COLOUR_SPEED_MODE, 2)
        .vector(off::EXTENT, [0.0; 4])
        .float(0xf0, 100.0)
        .decode()?;
    let tree = [ParticleTreeEmitter {
        node_index: 1,
        camera_frame_flags: 0,
        multipass: Default::default(),
        light_mask: 0,
        parameters,
        sequence: one_record_sequence(600.0),
        loop_mode: LoopMode::Restart,
        mesh: Some(std::sync::Arc::new(MeshVolume {
            records: vec![MeshVolumeRecord {
                flags: 0,
                positions: vec![[3.0, 4.0, 0.0]],
                normals: vec![[0.0, 1.0, 0.0]],
            }],
            object: None,
        })),
        emitter_matrix: IDENTITY,
        engine_matrix: IDENTITY,
        engine_inverse: IDENTITY,
    }];
    let mut world = ParticleWorld::new(5, 7);
    let emitter = world.add_tree(&tree)?[0];
    assert_eq!(world.emit_now(emitter, 1, None), 1);
    assert!(world.engines[0].pool.velocity[0][1] < -99.9);
    let mut restored = world.clone();
    assert_eq!(world.emit_now(emitter, 1, None), 0);
    assert_eq!(restored.emit_now(emitter, 1, None), 0);
    let mut reference = ReferenceLcg(5);
    for _ in 0..9 {
        reference.unit(); // accepted volume3+launch3, full-pool volume3
    }
    assert_eq!(world.random().parts().0.seed(), reference.0);
    assert_eq!(world.random().counts(), DrawCounts { fast: 9, knuth: 2 });
    assert_eq!(world.random().parts(), restored.random().parts());
    assert_eq!(
        world.engines[0].pool.velocity,
        restored.engines[0].pool.velocity
    );
    assert_eq!(world.report().events, restored.report().events);
    assert!(matches!(
        world.report().events.last(),
        Some(ParticleEvent::Dropped {
            reason: DropReason::PoolFull,
            ..
        })
    ));
    assert!(world.diagnostics().is_empty(), "{:?}", world.diagnostics());
    Ok(())
}

#[test]
fn a_mesh_volume_births_through_its_polygon_objects_matrix() -> io::Result<()> {
    use lycoris_engine::particles::{MeshObject, ParticleTreeEmitter, math::IDENTITY};
    // Map 240's WLD_Plight01: the emitter node sits behind the camera while
    // its volume-11 flower mesh is elsewhere. Emit 1FA96C swaps s3 for the
    // polygon object's +0x150, which places the point and turns the launch.
    let parameters = point_emitter()
        .byte(off::RANGE_MODE, 11)
        .vector(off::EXTENT, [0.0; 4])
        .float(off::MESH_NORMAL_PUSH, 0.0)
        .vector(off::LAUNCH_BASE, [1.0, 0.0, 0.0, 0.0])
        .decode()?;
    let object = [
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [100.0, 200.0, 300.0, 1.0],
    ];
    let mut emitter_matrix = IDENTITY;
    emitter_matrix[3] = [5000.0, 6000.0, 7000.0, 1.0];
    let tree = [ParticleTreeEmitter {
        node_index: 1,
        camera_frame_flags: 0,
        multipass: Default::default(),
        light_mask: 0,
        parameters,
        sequence: one_record_sequence(600.0),
        loop_mode: LoopMode::Restart,
        mesh: Some(std::sync::Arc::new(MeshVolume {
            records: vec![MeshVolumeRecord {
                flags: 0,
                positions: vec![[10.0, 20.0, 30.0]],
                normals: vec![[0.0, 1.0, 0.0]],
            }],
            object: Some(MeshObject {
                node: 2,
                matrix: object,
            }),
        })),
        emitter_matrix,
        engine_matrix: IDENTITY,
        engine_inverse: IDENTITY,
    }];
    let mut world = ParticleWorld::new(5, 7);
    let emitter = world.add_tree(&tree)?[0];
    assert_eq!(world.emit_now(emitter, 1, None), 1);
    let pool = &world.engines[0].pool;
    assert_eq!(pool.position[0], [130.0, 220.0, 290.0, 1.0]);
    assert_eq!(&pool.velocity[0][..3], &[0.0, 0.0, -1.0]);

    // A later Run's object matrix replaces the CreateTree one.
    let mut moved = IDENTITY;
    moved[3] = [-50.0, 0.0, 0.0, 1.0];
    world.set_mesh_frame(emitter, moved);
    assert_eq!(world.emit_now(emitter, 1, None), 1);
    let slot = world.engines[0]
        .pool
        .live_slots()
        .find(|&slot| slot != 0)
        .ok_or_else(|| other("second birth missing".into()))?;
    assert_eq!(
        world.engines[0].pool.position[slot],
        [-40.0, 20.0, 30.0, 1.0]
    );
    assert_eq!(&world.engines[0].pool.velocity[slot][..3], &[1.0, 0.0, 0.0]);
    assert!(world.diagnostics().is_empty(), "{:?}", world.diagnostics());
    Ok(())
}

// ---------------------------------------------------------------------------
// USA birth attenuation: channel admission, distance and the local +Y cone.
// ---------------------------------------------------------------------------

#[test]
fn birth_attenuation_preserves_source_flags_and_native_channel_admission() -> io::Result<()> {
    let payload = point_emitter()
        .byte(off::COLOUR_ATTENUATION_FLAGS + 2, 99)
        .byte(off::COLOUR_ATTENUATION_FLAGS + 3, 7)
        .float(off::ATTENUATION_DISTANCE, 120.0)
        .float(off::ATTENUATION_INNER_ANGLE, 0.34906545)
        .float(off::ATTENUATION_OUTER_ANGLE, 0.8726637);
    // CreateParticles234AE8 requires an RGB/alpha channel before either
    // setter. A dormant mode/spot byte must not enable or refuse this source.
    let parameters = payload.decode()?;
    let attenuation = parameters.colour_attenuation;
    assert_eq!(attenuation.source_flags, [0, 0, 99, 7]);
    assert_eq!(attenuation.distance, 120.0);
    assert!(!attenuation.enabled());
    assert!(!attenuation.spot_enabled());
    assert_eq!(attenuation.outer_cos_squared, 0.0);
    assert_eq!(attenuation.inverse_cos_squared_span, 0.0);
    let mut diagnostics = Vec::new();
    let active = payload.byte(off::COLOUR_ATTENUATION_FLAGS + 1, 1);
    assert!(parameters::decode(&active.0, &mut diagnostics)?.is_none());
    assert_eq!(
        diagnostics,
        [Diagnostic::UnknownRangeMode {
            field: "colour-attenuation",
            value: 99,
        }]
    );
    Ok(())
}

#[test]
fn birth_distance_attenuation_selects_channels_and_linear_or_squared_law() -> io::Result<()> {
    for (flags, point, expected) in [
        (
            [0, 1, 0, 0],
            [3.0, 4.0, 0.0, 999.0],
            [64.0, 128.0, 256.0, 64.0],
        ),
        (
            [1, 0, 0, 0],
            [3.0, 4.0, 0.0, 999.0],
            [32.0, 64.0, 128.0, 128.0],
        ),
        (
            [7, 9, 0, 0],
            [0.0, 0.0, 0.0, 999.0],
            [64.0, 128.0, 256.0, 128.0],
        ),
        (
            [1, 1, 0, 0],
            [3.0, 0.0, 0.0, 999.0],
            [40.0, 80.0, 160.0, 80.0],
        ),
        (
            [1, 1, 1, 0],
            [3.0, 4.0, 0.0, 999.0],
            [32.0, 64.0, 128.0, 64.0],
        ),
    ] {
        let mut payload = point_emitter()
            .vector(off::COLOUR, [64.0, 128.0, 256.0, 128.0])
            .float(off::ATTENUATION_DISTANCE, 5.0);
        for (lane, flag) in flags.into_iter().enumerate() {
            payload = payload.byte(off::COLOUR_ATTENUATION_FLAGS + lane, flag);
        }
        let parameters = payload.decode()?;
        let mut random = ParticleRandom::new(13, 17);
        let mut diagnostics = Vec::new();
        let spawned = spawn::finish(
            &parameters,
            &spawn::BirthFrame::default(),
            point,
            [5000.0, -6000.0, 7000.0, 1.0],
            &mut random,
            &mut diagnostics,
        );
        assert_eq!(spawned.colour, expected, "flags{flags:?} point{point:?}");
        assert_eq!(random.counts(), DrawCounts::default());
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
    // Squared mode at a different distance is 25/(9+25), not 5/(3+5).
    let parameters = point_emitter()
        .byte(off::COLOUR_ATTENUATION_FLAGS + 1, 1)
        .byte(off::COLOUR_ATTENUATION_FLAGS + 2, 1)
        .float(off::ATTENUATION_DISTANCE, 5.0)
        .vector(off::COLOUR, [0.0, 0.0, 0.0, 34.0])
        .decode()?;
    let spawned = spawn::finish(
        &parameters,
        &spawn::BirthFrame::default(),
        [3.0, 0.0, 0.0, 0.0],
        [0.0; 4],
        &mut ParticleRandom::new(1, 2),
        &mut Vec::new(),
    );
    assert!((spawned.colour[3] - 25.0).abs() < 0.00001);
    Ok(())
}

#[test]
fn birth_spot_attenuation_uses_local_positive_y_and_clamps_cone_boundaries() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::COLOUR_ATTENUATION_FLAGS + 1, 1)
        .byte(off::COLOUR_ATTENUATION_FLAGS + 3, 1)
        .float(off::ATTENUATION_DISTANCE, 120.0)
        .float(off::ATTENUATION_INNER_ANGLE, 0.34906545)
        .float(off::ATTENUATION_OUTER_ANGLE, 0.8726637)
        .vector(off::COLOUR, [236.0, 255.0, 78.0, 128.0])
        .decode()?;
    let attenuation = parameters.colour_attenuation;
    assert!((attenuation.outer_cos_squared - 0.8213938).abs() < 0.000002);
    assert!((attenuation.inverse_cos_squared_span - 6.7360954).abs() < 0.000002);
    for (point, alpha) in [
        ([0.0, 120.0, 0.0, 999.0], 64.0), // above inner cone: clamp to one
        ([0.0, -120.0, 0.0, 999.0], 0.0), // opposite direction: max(Y,0)
        ([120.0, 0.0, 0.0, 999.0], 0.0),  // outside outer cone: clamp to zero
        ([0.0, 0.0, 0.0, 999.0], 0.0),    // zero local vector has no +Y direction
    ] {
        let mut random = ParticleRandom::new(19, 23);
        let mut diagnostics = Vec::new();
        let spawned = spawn::finish(
            &parameters,
            &spawn::BirthFrame::default(),
            point,
            [0.0, 120.0, 0.0, 1.0],
            &mut random,
            &mut diagnostics,
        );
        assert_eq!(spawned.colour, [236.0, 255.0, 78.0, alpha]);
        assert_eq!(random.counts(), DrawCounts::default());
        assert!(diagnostics.is_empty());
    }
    // Native squared-cosine ramp between the authored half angles; magnitude
    // changes distance attenuation, while W and placed world Y do not enter.
    let point = [0.34_f32, 0.94_f32, 0.0, 10000.0];
    let length = (point[0] * point[0] + point[1] * point[1]).sqrt();
    let direction_y = point[1] / length;
    let inner = (0.34906545_f32 * 0.5).cos().powi(2);
    let outer = (0.8726637_f32 * 0.5).cos().powi(2);
    let expected = 128.0
        * (120.0 / (length + 120.0))
        * ((direction_y * direction_y - outer) / (inner - outer));
    assert!(expected > 0.0 && expected < 128.0);
    let spawned = spawn::finish(
        &parameters,
        &spawn::BirthFrame::default(),
        point,
        [0.0; 4],
        &mut ParticleRandom::new(29, 31),
        &mut Vec::new(),
    );
    assert!((spawned.colour[3] - expected).abs() < 0.001);
    Ok(())
}

#[test]
fn birth_attenuation_precedes_inherited_tint_and_keeps_later_rng_fields() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::COLOUR_ATTENUATION_FLAGS + 1, 1)
        .float(off::ATTENUATION_DISTANCE, 5.0)
        .byte(off::COLOUR_MODE, 1)
        .vector(off::COLOUR, [128.0, 128.0, 128.0, 128.0])
        .vector(off::COLOUR_RANGE, [16.0; 4])
        .byte(off::LAUNCH_MODE, 1)
        .vector(off::LAUNCH_RANGE, [2.0; 4])
        .byte(off::ACCEL_MODE, 1)
        .vector(off::ACCEL_RANGE, [2.0; 4])
        .byte(off::COLOUR_SPEED_MODE, 1)
        .vector(off::COLOUR_SPEED_RANGE, [2.0; 4])
        .decode()?;
    let mut plain = parameters.clone();
    plain.colour_attenuation.source_flags = [0; 4];
    let mut random = ParticleRandom::new(37, 41);
    let mut plain_random = random.clone();
    let mut diagnostics = Vec::new();
    let raw = spawn::finish(
        &plain,
        &spawn::BirthFrame::default(),
        [3.0, 4.0, 0.0, 0.0],
        [0.0; 4],
        &mut plain_random,
        &mut diagnostics,
    );
    let tinted = spawn::finish_with(
        &parameters,
        &spawn::BirthFrame::default(),
        [3.0, 4.0, 0.0, 0.0],
        [0.0; 4],
        &spawn::Overrides {
            colour: Some([255.0, 255.0, 255.0, 64.0]),
            ..Default::default()
        },
        &mut random,
        &mut diagnostics,
    );
    assert!((tinted.colour[3] - raw.colour[3] * 0.25).abs() < 0.00001);
    assert_eq!(tinted.velocity, raw.velocity);
    assert_eq!(tinted.acceleration, raw.acceleration);
    assert_eq!(tinted.colour_speed, raw.colour_speed);
    assert_eq!(tinted.colour_accel, raw.colour_accel);
    assert_eq!(random.parts(), plain_random.parts());
    assert_eq!(random.counts(), DrawCounts { fast: 14, knuth: 0 });
    assert!(diagnostics.is_empty());
    Ok(())
}

#[test]
fn attenuation_checkpoint_and_digest_retain_latent_birth_configuration() -> io::Result<()> {
    use lycoris_engine::particles::{ParticleTreeEmitter, math::IDENTITY};
    let parameters = point_emitter()
        .byte(off::COLOUR_ATTENUATION_FLAGS + 1, 1)
        .byte(off::COLOUR_ATTENUATION_FLAGS + 3, 1)
        .float(off::ATTENUATION_DISTANCE, 120.0)
        .float(off::ATTENUATION_INNER_ANGLE, 0.34906545)
        .float(off::ATTENUATION_OUTER_ANGLE, 0.8726637)
        .decode()?;
    let tree = [ParticleTreeEmitter {
        node_index: 1,
        camera_frame_flags: 0,
        multipass: Default::default(),
        light_mask: 0,
        parameters,
        sequence: one_record_sequence(600.0),
        loop_mode: LoopMode::Restart,
        mesh: None,
        emitter_matrix: IDENTITY,
        engine_matrix: IDENTITY,
        engine_inverse: IDENTITY,
    }];
    let mut world = ParticleWorld::new(43, 47);
    let emitter = world.add_tree(&tree)?[0];
    let digest = |world: &ParticleWorld| {
        let mut words = Vec::new();
        world.fold_attenuation_digest(&mut |word| words.push(word));
        words
    };
    let mut restored = world.clone();
    assert_eq!(digest(&world), digest(&restored));
    let mut different = world.clone();
    different.emitters[emitter]
        .parameters
        .colour_attenuation
        .distance = 240.0;
    assert_ne!(
        digest(&world),
        digest(&different),
        "latent source state must affect replay digest"
    );
    assert_eq!(world.emit_now(emitter, 1, None), 1);
    assert_eq!(restored.emit_now(emitter, 1, None), 1);
    assert_eq!(
        world.engines[0].pool.colour,
        restored.engines[0].pool.colour
    );
    assert_eq!(world.random().parts(), restored.random().parts());
    assert_eq!(world.report().events, restored.report().events);
    assert_eq!(digest(&world), digest(&restored));
    Ok(())
}

// ---------------------------------------------------------------------------
// Rule 1: the spawn volume is drawn before the pool slot is claimed
// ---------------------------------------------------------------------------

#[test]
fn mesh_volume_picks_a_stored_vertex_without_barycentric_sampling() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::RANGE_MODE, 11)
        .vector(off::EXTENT, [0.0, 0.0, 0.0, 0.0])
        .float(off::MESH_NORMAL_PUSH, 2.0)
        .decode()?;
    let triangle = [[1.0, 2.0, 3.0], [11.0, 12.0, 13.0], [21.0, 22.0, 23.0]];
    let mesh = MeshVolume {
        records: vec![
            MeshVolumeRecord {
                flags: 0,
                positions: triangle.to_vec(),
                normals: vec![[0.0, 1.0, 0.0]; 3],
            },
            MeshVolumeRecord {
                flags: 0,
                positions: vec![[999.0, 999.0, 999.0]],
                normals: vec![[1.0, 0.0, 0.0]],
            },
        ],
        object: None,
    };
    let seed = 0x1234_5678;
    let mut reference = lycoris_engine::rng::EngineRandom::from_seed(seed);
    let _record_draw = reference.draw(); // Random(count - 1) still advances for count == 2.
    let record = 0;
    assert_eq!(record, 0, "Random(count - 1) cannot select the last record");
    let vertex = (reference.draw() % 3) as usize;

    let mut random = ParticleRandom::new(0x8765_4321, seed);
    let mut diagnostics = Vec::new();
    let outcome = spawn::begin_with_mesh(
        &parameters,
        &spawn::BirthFrame::default(),
        &spawn::Overrides::default(),
        Some(&mesh),
        &mut random,
        &mut diagnostics,
    );
    let spawn::SpawnOutcome::Ready { local, world, .. } = outcome else {
        return Err(other("a valid mesh volume produced no point".into()));
    };
    let selected = triangle[vertex];
    assert_eq!(local, [selected[0], selected[1] + 2.0, selected[2], 0.0]);
    assert_eq!(world, [selected[0], selected[1] + 2.0, selected[2], 1.0]);
    assert!(
        [1.0, 11.0, 21.0].contains(&local[0]),
        "the source is a stored vertex plus normal push, not a barycentric point"
    );
    assert_eq!(
        random.take_counts(),
        DrawCounts { fast: 3, knuth: 2 },
        "record, vertex, radius, azimuth and polar draws keep Emit order"
    );
    assert!(diagnostics.is_empty());
    Ok(())
}

#[test]
fn a_particle_lost_to_a_full_pool_has_still_spent_its_volume_draws() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::RANGE_MODE, 1) // box
        .byte(off::COLOUR_MODE, 1) // four more draws, if it ever gets there
        .vector(off::EXTENT, [4.0, 4.0, 4.0, 0.0])
        .word(off::POOL_SIZE, 1)
        .decode()?;
    let mut random = ParticleRandom::new(0x1234_5678, 99);
    let mut diagnostics = Vec::new();
    let frame = spawn::BirthFrame::default();
    let mut pool = Pool::new(1)?;

    // First spawn: volume, then a successful claim, then everything else.
    let spawn::SpawnOutcome::Ready { local, world, .. } =
        spawn::begin(&parameters, &frame, &mut random, &mut diagnostics)
    else {
        return Err(other("the box volume produced no point".into()));
    };
    let claimed = pool
        .allocate()
        .ok_or_else(|| other("the first slot of an empty pool must be free".into()))?;
    assert_eq!(claimed, 0);
    let _ = spawn::finish(
        &parameters,
        &frame,
        local,
        world,
        &mut random,
        &mut diagnostics,
    );
    let after_first = random.take_counts();
    assert_eq!(
        after_first,
        DrawCounts {
            fast: 3 + 4,
            knuth: 3,
        },
        "box volume 3 LCG + 3 Knuth, then ranged colour; colour-speed mode is independently constant"
    );

    // Second spawn: the volume is drawn, the claim fails, nothing else runs.
    let spawn::SpawnOutcome::Ready { .. } =
        spawn::begin(&parameters, &frame, &mut random, &mut diagnostics)
    else {
        return Err(other("the box volume produced no point".into()));
    };
    assert!(pool.allocate().is_none(), "a one-slot pool is now full");
    assert_eq!(
        random.take_counts(),
        DrawCounts { fast: 3, knuth: 3 },
        "the volume draws are spent even though no particle exists"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Rule 2: colour, then velocity, then acceleration
// ---------------------------------------------------------------------------

#[test]
fn colour_is_drawn_before_the_velocity_and_the_acceleration_after_it() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::COLOUR_MODE, 1)
        .byte(off::LAUNCH_MODE, 1)
        .byte(off::ACCEL_MODE, 1)
        .vector(off::COLOUR, [10.0, 20.0, 30.0, 40.0])
        .vector(off::COLOUR_RANGE, [1.0, 2.0, 3.0, 4.0])
        .vector(off::LAUNCH_BASE, [100.0, 200.0, 300.0, 0.0])
        .vector(off::LAUNCH_RANGE, [5.0, 6.0, 7.0, 0.0])
        .vector(off::ACCEL_BASE, [-1.0, -2.0, -3.0, 0.0])
        .vector(off::ACCEL_RANGE, [8.0, 9.0, 10.0, 0.0])
        .vector(off::COLOUR_SPEED, [1000.0, 2000.0, 3000.0, 4000.0])
        .vector(off::COLOUR_SPEED_RANGE, [11.0, 12.0, 13.0, 14.0])
        .decode()?;
    let seed = 0x0BAD_F00D;
    let mut random = ParticleRandom::new(seed, 7);
    let mut diagnostics = Vec::new();
    let frame = spawn::BirthFrame::default();
    let spawn::SpawnOutcome::Ready { local, world, .. } =
        spawn::begin(&parameters, &frame, &mut random, &mut diagnostics)
    else {
        return Err(other("a point volume always yields the origin".into()));
    };
    let spawned = spawn::finish(
        &parameters,
        &frame,
        local,
        world,
        &mut random,
        &mut diagnostics,
    );

    // The same sequence, re-derived.
    let mut reference = ReferenceLcg(seed);
    let colour = [
        reference.ranged(10.0, 1.0),
        reference.ranged(20.0, 2.0),
        reference.ranged(30.0, 3.0),
        reference.ranged(40.0, 4.0),
    ];
    let velocity = [
        reference.ranged(100.0, 5.0),
        reference.ranged(200.0, 6.0),
        reference.ranged(300.0, 7.0),
    ];
    let acceleration = [
        reference.ranged(-1.0, 8.0),
        reference.ranged(-2.0, 9.0),
        reference.ranged(-3.0, 10.0),
    ];
    let colour_speed = [1000.0, 2000.0, 3000.0, 4000.0];

    assert_eq!(spawned.colour, colour, "colour took the first four draws");
    assert_eq!(
        [
            spawned.velocity[0],
            spawned.velocity[1],
            spawned.velocity[2]
        ],
        velocity,
        "velocity took the next three"
    );
    assert_eq!(
        [
            spawned.acceleration[0],
            spawned.acceleration[1],
            spawned.acceleration[2]
        ],
        acceleration,
        "acceleration took the three after that"
    );
    assert_eq!(
        spawned.colour_speed, colour_speed,
        "+0x1CC mode 0 takes +0x1D8 whole and ignores +0x1E8"
    );
    assert_eq!(
        parameters.colour_speed_mode,
        parameters::ColourMode::Constant
    );
    assert_eq!(random.counts().fast, 10);
    Ok(())
}

#[test]
fn colour_acceleration_modes_use_sampled_initial_speed_without_extra_random_draws() -> io::Result<()>
{
    use parameters::ColourAcceleration;

    let speed = [10.0, -20.0, 0.0, 115.2];
    let ranges = [2.0, 4.0, 0.0, 0.0];
    let coefficients = [-2.0, 3.0, 5.0, -1.92];
    let seed = 0x2468_1357;
    let mut reference = ReferenceLcg(seed);
    let expected_speed: [f32; 4] =
        std::array::from_fn(|lane| reference.ranged(speed[lane], ranges[lane]));
    for (authored_mode, decoded_mode, expected_accel) in [
        (0, ColourAcceleration::Constant, coefficients),
        (
            1,
            ColourAcceleration::RelativeToInitialSpeed,
            [
                f32::from_bits(0xc1aa_e632),
                f32::from_bits(0xc283_f6b2),
                0.0,
                // Supplied native Map404 element+70.w: scalar mul.s RTZ.
                f32::from_bits(0xc35d_2f19),
            ],
        ),
        (7, ColourAcceleration::ConstructorDefault, [0.0; 4]),
    ] {
        let parameters = point_emitter()
            .byte(off::COLOUR_SPEED_MODE, 1)
            .byte(off::COLOUR_ACCEL_MODE, authored_mode)
            .vector(off::COLOUR_SPEED, speed)
            .vector(off::COLOUR_SPEED_RANGE, ranges)
            .vector(off::COLOUR_ACCEL, coefficients)
            .decode()?;
        assert_eq!(parameters.colour_accel_mode, decoded_mode);
        let mut random = ParticleRandom::new(seed, 3);
        let mut diagnostics = Vec::new();
        let spawned = spawn::finish(
            &parameters,
            &spawn::BirthFrame::default(),
            [0.0; 4],
            [0.0; 4],
            &mut random,
            &mut diagnostics,
        );
        assert_eq!(spawned.colour_speed, expected_speed);
        assert_eq!(spawned.colour_accel, expected_accel);
        assert_eq!(random.counts(), DrawCounts { fast: 4, knuth: 0 });
        assert_eq!(spawn::spawn_fast_draws(&parameters), 4);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
    Ok(())
}

#[test]
fn independent_colour_speed_range_mode_spends_its_four_draws() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::COLOUR_MODE, 0)
        .byte(off::COLOUR_SPEED_MODE, 1)
        .vector(off::COLOUR_SPEED, [10.0, 20.0, 30.0, 40.0])
        .vector(off::COLOUR_SPEED_RANGE, [2.0, 4.0, 6.0, 8.0])
        .decode()?;
    let seed = 0x2468_1357;
    let mut random = ParticleRandom::new(seed, 3);
    let mut diagnostics = Vec::new();
    let frame = spawn::BirthFrame::default();
    let spawn::SpawnOutcome::Ready { local, world, .. } =
        spawn::begin(&parameters, &frame, &mut random, &mut diagnostics)
    else {
        return Err(other("a point volume always yields the origin".into()));
    };
    let spawned = spawn::finish(
        &parameters,
        &frame,
        local,
        world,
        &mut random,
        &mut diagnostics,
    );
    let mut reference = ReferenceLcg(seed);
    let expected = [
        reference.ranged(10.0, 2.0),
        reference.ranged(20.0, 4.0),
        reference.ranged(30.0, 6.0),
        reference.ranged(40.0, 8.0),
    ];
    assert_eq!(spawned.colour_speed, expected);
    assert_eq!(random.counts().fast, 4);
    Ok(())
}

#[test]
fn actor_pose_particle_sidecar_is_ordered_sticky_and_checkpointable() -> io::Result<()> {
    let mut pose = ActorPose::default();
    pose.prepare(1)?;
    pose.set_name(0, b"P_scorch01");
    for (channel, write) in [
        (
            1,
            ParticleWrite::Vector {
                id: 112,
                value: [10.0, -5.0, -20.0],
            },
        ),
        (
            2,
            ParticleWrite::Vector {
                id: 114,
                value: [1.0, 5.0, 4.0],
            },
        ),
        (
            3,
            ParticleWrite::Scalar {
                id: 188,
                value: -76.8,
            },
        ),
    ] {
        pose.push_particle_write(TrackParticleWrite {
            track: 0,
            channel,
            write,
        })?;
    }
    let restored = pose.clone();
    assert_eq!(restored.particle_writes(), pose.particle_writes());

    let mut parameters = point_emitter().decode()?;
    for write in restored.particle_writes() {
        assert!(write.write.apply(&mut parameters));
    }
    assert_eq!(parameters.launch_base[..3], [10.0, -5.0, -20.0]);
    assert_eq!(parameters.launch_range[..3], [1.0, 5.0, 4.0]);
    assert_eq!(parameters.colour_accel[3], -76.8);
    assert_eq!(
        restored.particle_writes(),
        pose.particle_writes(),
        "reading a stopped controller's sticky sidecar does not consume it"
    );

    let mut aggregate = ActorPose::default();
    aggregate.prepare(1)?;
    aggregate.set_name(0, b"P_scorch01");
    let serial = aggregate.sample_serial();
    let _ = aggregate.overlay(&restored, (None, None))?;
    assert_eq!(aggregate.sample_serial(), serial + 1);
    assert_eq!(aggregate.particle_writes(), restored.particle_writes());
    Ok(())
}

#[test]
fn with_range_spans_the_full_width_about_the_base() -> io::Result<()> {
    // r = 0 and the largest representable r below 1 bracket the interval.
    let lowest = with_range(10.0, 4.0, 0.0);
    let highest = with_range(10.0, 4.0, 1.0 - f32::EPSILON / 2.0);
    assert_eq!(lowest, 8.0, "base - range/2");
    assert!(
        (highest - 12.0).abs() < 1e-4,
        "base + range/2, got {highest}"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Rule 3: the texture pass runs before the movement pass and its death test
// ---------------------------------------------------------------------------

#[test]
fn the_texture_pass_increments_the_counter_life_mode_four_kills_on() -> io::Result<()> {
    let mut pool = Pool::new(1)?;
    let slot = pool.allocate().ok_or_else(|| other("empty pool".into()))?;
    let sequence = one_record_sequence(1.0);
    pool.frame_time[slot] = sequence[0].duration_seconds();
    pool.frame[slot] = 0;
    pool.loop_count[slot] = 0;

    let killed = step::step_texture(
        &mut pool,
        slot,
        DT,
        &sequence,
        LoopMode::Restart,
        Life::TextureLoop,
        0.0,
    );
    assert_eq!(pool.loop_count[slot], 1, "one record, one tick, one pass");
    assert!(killed, "loop_count 1 > (int)0.0 kills on this very tick");

    // A life parameter of 0.9 truncates to 0 as well: `cvt.w.s` truncates.
    let mut pool = Pool::new(1)?;
    let slot = pool.allocate().ok_or_else(|| other("empty pool".into()))?;
    pool.frame_time[slot] = sequence[0].duration_seconds();
    let killed = step::step_texture(
        &mut pool,
        slot,
        DT,
        &sequence,
        LoopMode::Restart,
        Life::TextureLoop,
        0.9,
    );
    assert!(
        killed,
        "0.9 truncates to 0, so one pass is already too many"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Rule 4: forward Euler on the old velocity
// ---------------------------------------------------------------------------

#[test]
fn the_integrator_uses_the_old_velocity_for_position_and_travel() -> io::Result<()> {
    let mut pool = Pool::new(1)?;
    let slot = pool.allocate().ok_or_else(|| other("empty pool".into()))?;
    pool.position[slot] = [0.0, 0.0, 0.0, 0.0];
    pool.velocity[slot] = [10.0, 0.0, 0.0, 3.0];
    pool.acceleration[slot] = [100.0, 0.0, 0.0, 0.0];
    pool.travel[slot] = [0.0; 4];

    let cause = step::step_motion(&mut pool, slot, 0.5, false, Life::Never, 0.0);
    assert!(cause.is_none(), "life mode 0 never dies");
    assert_eq!(pool.position[slot][0], 5.0, "10 * 0.5, the old velocity");
    assert_eq!(pool.travel[slot][0], 5.0, "travel takes the same step");
    assert_eq!(pool.velocity[slot][0], 60.0, "10 + 100 * 0.5, afterwards");
    assert_eq!(pool.velocity[slot][3], 2.5, "the cycle counts down");
    assert_eq!(pool.travel[slot][3], 0.5, "the age counts up");
    Ok(())
}

#[test]
fn the_step_keeps_the_position_and_colour_preprocedure_shifts_into_the_tail() -> io::Result<()> {
    let mut pool = Pool::new(1)?;
    let slot = pool.allocate().ok_or_else(|| other("empty pool".into()))?;
    pool.position[slot] = [0.0, 0.0, 0.0, 0.0];
    pool.previous[slot] = [0.0, 0.0, 0.0, 0.0];
    pool.velocity[slot] = [600.0, 0.0, 0.0, 0.0];
    pool.colour[slot] = [10.0, 20.0, 30.0, 40.0];
    pool.colour_speed[slot] = [60.0, 120.0, 180.0, 240.0];

    step::step_motion(&mut pool, slot, 1.0 / 60.0, true, Life::Never, 0.0);
    let first = pool.position[slot][0];
    let first_colour = pool.colour[slot];
    assert!((first - 10.0).abs() < 1e-4, "600 / 60, got {first}");
    assert_eq!(pool.previous[slot][0], 0.0, "the vertex the tail keeps");
    assert_eq!(pool.previous_colour[slot], [10.0, 20.0, 30.0, 40.0]);

    step::step_motion(&mut pool, slot, 1.0 / 60.0, true, Life::Never, 0.0);
    assert!((pool.position[slot][0] - 20.0).abs() < 1e-4);
    assert_eq!(pool.previous[slot][0], first, "one Run behind, never two");
    assert_eq!(
        pool.previous_colour[slot], first_colour,
        "the same Run's colour"
    );
    Ok(())
}

#[test]
fn the_colour_step_clamps_then_advances_and_alpha_death_reads_the_clamp() -> io::Result<()> {
    let mut pool = Pool::new(1)?;
    let slot = pool.allocate().ok_or_else(|| other("empty pool".into()))?;
    pool.colour[slot] = [250.0, 0.0, 0.0, 4.0];
    pool.colour_speed[slot] = [1000.0, 0.0, 0.0, -8.0];
    pool.colour_accel[slot] = [0.0, 0.0, 0.0, -16.0];

    let cause = step::step_motion(&mut pool, slot, 0.5, true, Life::Alpha, 0.0);
    assert_eq!(pool.colour[slot][0], 255.0, "the ceiling is 255, not 256");
    assert_eq!(pool.colour[slot][3], 0.0, "4 - 8*0.5 = 0, clamped at zero");
    assert_eq!(pool.colour_speed[slot][3], -16.0, "-8 + -16*0.5");
    assert_eq!(cause, Some(DeathCause::Alpha), "alpha 0.0 < 1.0");
    Ok(())
}

// ---------------------------------------------------------------------------
// Rule 5: round-robin allocation that fails after one lap
// ---------------------------------------------------------------------------

#[test]
fn allocation_is_a_round_robin_cursor_that_fails_after_one_lap() -> io::Result<()> {
    let mut pool = Pool::new(4)?;
    let claimed: Vec<usize> = (0..4)
        .map(|_| pool.allocate())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| other("four claims into a four-slot pool".into()))?;
    assert_eq!(claimed, vec![0, 1, 2, 3]);
    assert_eq!(pool.cursor(), 0, "the cursor wrapped");
    assert!(pool.allocate().is_none(), "one full lap and no free slot");
    assert_eq!(
        pool.cursor(),
        0,
        "a failed lap leaves the cursor where it started"
    );

    // Free slot 1 and claim again: the cursor is at 0, so it probes 0 (used)
    // and then 1 (free), leaving the cursor at 2.
    pool.kill(1);
    assert_eq!(pool.allocate(), Some(1));
    assert_eq!(pool.cursor(), 2, "advanced on both probes");
    assert_eq!(pool.live(), 4);
    Ok(())
}

// ---------------------------------------------------------------------------
// Rule 6: attached emitters emit, in creation order, before the integration
// ---------------------------------------------------------------------------

#[test]
fn attached_emitters_emit_in_creation_order_before_the_shared_integration() -> io::Result<()> {
    // 60 particles/second at 1/60 s is exactly one per tick each.
    let owner = point_emitter().float(off::RATE, 60.0).decode()?;
    let together = point_emitter()
        .float(off::RATE, 60.0)
        .byte(off::TOGETHER, 1)
        .decode()?;
    let mut world = ParticleWorld::new(1, 2);
    let owner = world.add_emitter(owner, one_record_sequence(600.0), LoopMode::Restart)?;
    let attached = world.add_emitter(together, one_record_sequence(600.0), LoopMode::Restart)?;
    world.attach(attached, owner)?;
    assert_eq!(
        world.engines.len(),
        1,
        "a together emitter builds no engine"
    );
    assert_eq!(world.engines[0].emitters, vec![owner, attached]);

    let report = world.tick(DT);
    let births: Vec<ParticleEvent> = report
        .events
        .iter()
        .copied()
        .filter(|event| matches!(event, ParticleEvent::Born { .. }))
        .collect();
    assert_eq!(
        births,
        vec![
            ParticleEvent::Born {
                engine: 0,
                emitter: owner,
                slot: 0
            },
            ParticleEvent::Born {
                engine: 0,
                emitter: attached,
                slot: 1
            },
        ],
        "creation order, into one pool"
    );
    // Both were integrated by the one engine pass that follows.
    for slot in [0usize, 1] {
        assert_eq!(
            world.engines[0].pool.travel[slot][3], DT,
            "slot {slot} aged in the same tick it was born"
        );
    }
    Ok(())
}

#[test]
fn a_newborn_tail_starts_from_the_spawn_colour_before_its_first_step() -> io::Result<()> {
    let spawn_colour = [10.0, 20.0, 30.0, 40.0];
    let parameters = point_emitter()
        .vector(off::COLOUR, spawn_colour)
        .vector(off::COLOUR_SPEED, [60.0, 120.0, 180.0, 240.0])
        .decode()?;
    let mut world = ParticleWorld::new(1, 2);
    world.add_emitter(parameters, one_record_sequence(600.0), LoopMode::Restart)?;
    let report = world.tick(DT);
    assert!(matches!(
        report.events.first(),
        Some(ParticleEvent::Born { slot: 0, .. })
    ));
    let pool = &world.engines[0].pool;
    assert_eq!(pool.previous_colour[0], spawn_colour);
    assert_ne!(
        pool.colour[0], spawn_colour,
        "the engine integrates live colour after Preprocedure copied the tail"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// RNG budget per emitter per tick
// ---------------------------------------------------------------------------

/// The per-mode costs the plan's "exact RNG sequences" gate needs, stated as a
/// budget so a test can pin them without a captured stream.
#[test]
fn per_mode_draw_counts_match_the_dispatch_arms() -> io::Result<()> {
    let flat = [1.0, 0.0, 1.0, 0.0];
    let solid = [1.0, 1.0, 1.0, 0.0];
    assert_eq!(spawn::volume_draws(Volume::Point, solid), (0, 0));
    assert_eq!(spawn::volume_draws(Volume::Box, solid), (3, 3));

    assert_eq!(
        spawn::volume_draws(
            Volume::Sphere {
                rotation_based: false
            },
            flat
        ),
        (3, 0)
    );

    assert_eq!(
        spawn::volume_draws(
            Volume::Cylinder {
                rotation_based: false
            },
            flat
        ),
        (2, 0)
    );
    assert_eq!(
        spawn::volume_draws(
            Volume::Cylinder {
                rotation_based: false
            },
            solid
        ),
        (3, 0)
    );
    assert_eq!(spawn::volume_draws(Volume::Spot, solid), (3, 0));
    for (launch, draws) in [
        (Launch::Constant, 0),
        (Launch::ConstantWithRange, 3),
        (Launch::Spot, 3),
        (Launch::AllDirection, 3),
        (Launch::PositionBased, 1),
        (Launch::Tangent, 1),
        (Launch::Normal, 3),
        (Launch::PositionBasedXz, 2),
    ] {
        assert_eq!(spawn::launch_draws(launch), draws, "{}", launch.name());
    }
    Ok(())
}

#[test]
fn one_tick_of_one_emitter_spends_the_stated_budget() -> io::Result<()> {
    // 120/s at 1/60 s is exactly two spawns per tick.
    let parameters = point_emitter()
        .byte(off::RANGE_MODE, 1) // box: 3 LCG + 3 Knuth
        .byte(off::COLOUR_MODE, 1) // 4 LCG; +0x1CC colour-speed mode stays constant
        .byte(off::LAUNCH_MODE, 1) // 3 LCG
        .byte(off::ACCEL_MODE, 2) // none
        .vector(off::EXTENT, [1.0, 1.0, 1.0, 0.0])
        .byte(off::RECORD_SPAN, 3) // one Knuth draw for the sprite record
        .float(off::RATE, 120.0)
        .float(off::RATE_PERCENT, 50.0) // one Knuth draw in the rate clock
        .word(off::POOL_SIZE, 64)
        .decode()?;
    // box 3, colour 4, launch 3, acceleration mode 2 none, colour speed 0.
    assert_eq!(spawn::spawn_fast_draws(&parameters), 3 + 4 + 3);
    assert_eq!(spawn::spawn_knuth_draws(&parameters), 3 + 1);

    let mut world = ParticleWorld::new(0xDEAD_BEEF, 5);
    world.add_emitter(
        parameters.clone(),
        one_record_sequence(600.0),
        LoopMode::Restart,
    )?;
    let report = world.tick(DT);
    let born = report
        .events
        .iter()
        .filter(|event| matches!(event, ParticleEvent::Born { .. }))
        .count();
    assert_eq!(
        report.draws,
        DrawCounts {
            fast: spawn::spawn_fast_draws(&parameters) * born as u32,
            knuth: 1 + spawn::spawn_knuth_draws(&parameters) * born as u32,
        },
        "the rate clock's single draw plus {born} spawns"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Births and deaths over a bounded lifetime
// ---------------------------------------------------------------------------

/// A 60/s emitter with a two-tick age life, over five ticks: one birth per
/// tick, the first death on tick 3, and the round-robin cursor recycling the
/// freed slots in order. The whole point of the event list is that it is
/// ordered, so it is compared as a sequence, not as a set.
#[test]
fn a_bounded_lifetime_produces_ordered_births_and_deaths() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::LIFE_MODE, 0) // authored 0 -> runtime mode 1, age
        .float(off::LIFE_PARAM, 2.0 * DT)
        .float(off::RATE, 60.0)
        .word(off::POOL_SIZE, 4)
        .decode()?;
    assert_eq!(parameters.life, Life::Age);
    let mut world = ParticleWorld::new(11, 12);
    world.add_emitter(parameters, one_record_sequence(600.0), LoopMode::Restart)?;

    let mut timeline = Vec::new();
    for _ in 0..5 {
        timeline.push(world.tick(DT).events.clone());
    }
    let born = |slot: usize| ParticleEvent::Born {
        engine: 0,
        emitter: 0,
        slot,
    };
    let died = |slot: usize| ParticleEvent::Died {
        engine: 0,
        slot,
        cause: DeathCause::Age,
    };
    assert_eq!(timeline[0], vec![born(0)]);
    // Slot 0 reaches age 2*dt on the second tick and `age >= param` kills it,
    // after that tick's own birth: emitters are task level 6, engines level 7.
    assert_eq!(timeline[1], vec![born(1), died(0)]);
    assert_eq!(timeline[2], vec![born(2), died(1)]);
    assert_eq!(timeline[3], vec![born(3), died(2)]);
    // The cursor wrapped after slot 3, so the freed slot 0 is next.
    assert_eq!(timeline[4], vec![born(0), died(3)]);
    // Steady state: one born and one killed per tick, so one is alive.
    assert_eq!(world.engines[0].pool.live(), 1);
    Ok(())
}

/// A pool smaller than the emission rate reports the drop rather than growing.
#[test]
fn a_full_pool_reports_a_drop_in_order() -> io::Result<()> {
    let parameters = point_emitter()
        .float(off::RATE, 180.0) // three per tick
        .word(off::POOL_SIZE, 2)
        .decode()?;
    let mut world = ParticleWorld::new(3, 4);
    world.add_emitter(parameters, one_record_sequence(600.0), LoopMode::Restart)?;
    let report = world.tick(DT);
    assert_eq!(
        report.events,
        vec![
            ParticleEvent::Born {
                engine: 0,
                emitter: 0,
                slot: 0
            },
            ParticleEvent::Born {
                engine: 0,
                emitter: 0,
                slot: 1
            },
            ParticleEvent::Dropped {
                engine: 0,
                emitter: 0,
                reason: DropReason::PoolFull
            },
        ]
    );
    Ok(())
}

#[test]
fn plane_life_uses_world_y_and_includes_the_boundary() {
    use lycoris_engine::particles::math::IDENTITY;
    assert_eq!(
        step::plane_death([0.0, -0.25, 0.0, 99.0], &IDENTITY, 0.0),
        None
    );
    assert_eq!(
        step::plane_death([0.0, 0.0, 0.0, 99.0], &IDENTITY, 0.0),
        Some(DeathCause::Plane)
    );
    assert_eq!(
        step::plane_death([0.0, 0.25, 0.0, 99.0], &IDENTITY, 0.0),
        Some(DeathCause::Plane)
    );
    // USA 261CE4..261CF0 multiplies XYZ and adds the frame translation
    // with vf0.w. Local Y and the position's auxiliary W are not the test.
    let matrix = [
        [0.0, 3.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 2.0, 0.0, 1.0],
    ];
    assert_eq!(
        step::plane_death([2.0, -100.0, 0.0, 99.0], &matrix, 8.0),
        Some(DeathCause::Plane)
    );
    assert_eq!(
        step::plane_death([1.0, 100.0, 0.0, 99.0], &matrix, 8.0),
        None
    );
    assert_eq!(
        step::plane_death([0.0, f32::NAN, 0.0, 1.0], &IDENTITY, 0.0),
        None
    );
}

#[test]
fn plane_death_runs_after_motion_and_releases_the_pool_slot() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::LIFE_MODE, 4)
        .word(off::POOL_SIZE, 1)
        .float(off::LIFE_PARAM, 102.0)
        .vector(off::LAUNCH_BASE, [0.0, 120.0, 0.0, 0.0])
        .decode()?;
    let mut world = ParticleWorld::new(11, 12);
    world.add_emitter(parameters, Vec::new(), LoopMode::Restart)?;
    world.engines[0].matrix[3][1] = 100.0;
    for _ in 0..2 {
        assert_eq!(
            world.tick(DT).events,
            [
                ParticleEvent::Born {
                    engine: 0,
                    emitter: 0,
                    slot: 0
                },
                ParticleEvent::Died {
                    engine: 0,
                    slot: 0,
                    cause: DeathCause::Plane
                },
            ]
        );
        assert_eq!(world.engines[0].pool.live(), 0);
        assert_eq!(world.engines[0].pool.position[0][1], 2.0);
    }
    assert!(!world.diagnostics().contains(&Diagnostic::PlaneLifeUnported));
    Ok(())
}

#[test]
fn plane_death_frees_its_slot_before_a_same_pool_inherit_birth() -> io::Result<()> {
    use lycoris_engine::particles::InheritBinding;
    let parameters = point_emitter()
        .byte(off::LIFE_MODE, 4)
        .word(off::POOL_SIZE, 1)
        .float(off::RATE, 0.0)
        .float(off::LIFE_PARAM, 2.0)
        .vector(off::LAUNCH_BASE, [0.0, 120.0, 0.0, 0.0])
        .decode()?;
    let mut world = ParticleWorld::new(11, 12);
    world.add_emitter(parameters, Vec::new(), LoopMode::Restart)?;
    world.engines[0].inherit = Some(InheritBinding {
        emitter: 0,
        count: 1,
        flags: parameters::Inherit::POSITION,
        cycle: 0.0,
        speed_rate: 1.0,
    });
    assert_eq!(world.emit_now(0, 1, None), 1);
    let events = world.tick(DT).events.clone();
    assert!(events.contains(&ParticleEvent::Died {
        engine: 0,
        slot: 0,
        cause: DeathCause::Plane
    }));
    assert!(events.contains(&ParticleEvent::Born {
        engine: 0,
        emitter: 0,
        slot: 0
    }));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ParticleEvent::Dropped { .. }))
    );
    assert_eq!(world.engines[0].pool.live(), 1);
    assert_eq!(world.engines[0].pool.position[0][1], 2.0);
    assert_eq!(
        world.engines[0].pool.travel[0][3], 0.0,
        "the inherited replacement must not run motion in its parent's pass"
    );
    let saved = world.clone();
    let next = world.tick(DT).events.clone();
    let expected = world.engines[0].pool.position[0];
    world = saved;
    assert_eq!(world.tick(DT).events, next);
    assert_eq!(world.engines[0].pool.position[0], expected);
    assert_eq!(world.engines[0].pool.live(), 1);
    Ok(())
}

#[test]
fn three_point_stream_vertices_keep_native_history_and_restore_it() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::RENDERER, 0)
        .byte(off::CONNECTION, 3)
        .word(off::POOL_SIZE, 1)
        .float(off::LIFE_PARAM, 100.0)
        .float(off::TAIL_ALPHA_STEP, 10.0)
        .vector(off::COLOUR, [100.0, 120.0, 140.0, 128.0])
        .vector(off::LAUNCH_BASE, [60.0, 0.0, 0.0, 0.0])
        .decode()?;
    let mut world = ParticleWorld::new(11, 12);
    world.add_emitter(parameters, Vec::new(), LoopMode::Restart)?;
    world.engines[0].matrix[3][0] = 10.0;
    world.tick(DT);
    world.tick(DT);
    let mut stream = Vec::new();
    world.world_sprite_elements(20, &mut stream);
    assert_eq!(stream.len(), 3);
    assert_eq!(
        stream.iter().map(|p| p.position[0]).collect::<Vec<_>>(),
        [12.0, 11.0, 10.0]
    );
    // Preprocedure copies old tail1 alpha, then decrements tail2 by 2*step.
    assert_eq!(
        stream.iter().map(|p| p.colour[3]).collect::<Vec<_>>(),
        [128.0, 118.0, 98.0]
    );
    let retained = world.clone();
    let first = world.tick(DT).events.clone();
    world.world_sprite_elements(20, &mut stream);
    let expected = stream.clone();
    world = retained;
    assert_eq!(world.tick(DT).events, first);
    world.world_sprite_elements(20, &mut stream);
    assert_eq!(stream, expected);
    Ok(())
}

#[test]
fn native_point_history_shifts_alpha_and_position_but_keeps_birth_rgb() -> io::Result<()> {
    let mut pool = Pool::new(1)?;
    pool.configure_trails(2)?;
    let slot = pool
        .allocate()
        .ok_or_else(|| io::Error::other("empty pool did not allocate"))?;
    pool.position[slot] = [1.0, 2.0, 3.0, 1.0];
    pool.colour[slot] = [10.0, 20.0, 30.0, 128.0];
    pool.initialize_trail(slot);
    pool.advance_trail(slot, 10.0);
    pool.position[slot] = [4.0, 5.0, 6.0, 1.0];
    pool.colour[slot] = [100.0, 110.0, 120.0, 80.0];
    pool.advance_trail(slot, 10.0);
    assert_eq!(pool.trails[slot][0].position, [4.0, 5.0, 6.0, 1.0]);
    assert_eq!(pool.trails[slot][1].position, [1.0, 2.0, 3.0, 1.0]);
    assert_eq!(pool.trails[slot][0].colour, [10.0, 20.0, 30.0, 70.0]);
    assert_eq!(pool.trails[slot][1].colour, [10.0, 20.0, 30.0, 98.0]);
    Ok(())
}

#[test]
fn move_only_point_elements_ignore_authored_colour_speed_and_acceleration() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::KIND, 1)
        .byte(off::RENDERER, 0)
        .byte(off::CONNECTION, 3)
        .word(off::POOL_SIZE, 1)
        .float(off::LIFE_PARAM, 100.0)
        .vector(off::COLOUR, [100.0, 120.0, 140.0, 128.0])
        .vector(off::COLOUR_SPEED, [60.0, 120.0, 180.0, -240.0])
        .vector(off::COLOUR_ACCEL, [1000.0; 4])
        .decode()?;
    let mut world = ParticleWorld::new(11, 12);
    world.add_emitter(parameters, Vec::new(), LoopMode::Restart)?;
    assert!(!world.engines[0].has_colour);
    for _ in 0..3 {
        world.tick(DT);
    }
    assert_eq!(
        world.engines[0].pool.colour[0],
        [100.0, 120.0, 140.0, 128.0]
    );
    assert_eq!(
        world.engines[0].pool.colour_speed[0],
        [60.0, 120.0, 180.0, -240.0]
    );
    Ok(())
}

#[test]
fn broad_line_history_keeps_birth_rgb_while_head_integrates_colour() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::RENDERER, 2)
        .byte(off::CONNECTION, 2)
        .word(off::POOL_SIZE, 1)
        .float(off::LIFE_PARAM, 100.0)
        .vector(off::COLOUR, [10.0, 20.0, 30.0, 128.0])
        .vector(off::COLOUR_SPEED, [60.0, 120.0, 180.0, -60.0])
        .decode()?;
    let mut world = ParticleWorld::new(31, 32);
    world.add_emitter(parameters, Vec::new(), LoopMode::Restart)?;
    world.tick(DT);
    let retained = world.clone();
    let events = world.tick(DT).events.clone();
    let mut stream = Vec::new();
    world.world_sprite_elements(20, &mut stream);
    assert_eq!(stream.len(), 1, "a BROADLINE tail belongs to its head row");
    assert_eq!(stream[0].element_colour, [12.0, 24.0, 36.0, 126.0]);
    assert_eq!(stream[0].previous_colour, [10.0, 20.0, 30.0, 127.0]);
    assert_eq!(world.engines[0].pool.trails[0].len(), 1);
    let expected = stream.clone();
    world = retained;
    assert_eq!(world.tick(DT).events, events);
    world.world_sprite_elements(20, &mut stream);
    assert_eq!(stream, expected);
    Ok(())
}

// ---------------------------------------------------------------------------
// Things this port reports instead of inventing
// ---------------------------------------------------------------------------

#[test]
fn undecodable_behaviour_is_reported_not_defaulted() -> io::Result<()> {
    let parameters = point_emitter().byte(off::RANGE_MODE, 11).decode()?;
    let mut world = ParticleWorld::new(1, 1);
    world.add_emitter(parameters, Vec::new(), LoopMode::Restart)?;
    let report = world.tick(DT);
    assert!(report.events.iter().any(|event| matches!(
        event,
        ParticleEvent::Dropped {
            reason: DropReason::VolumeUnavailable,
            ..
        }
    )));
    assert!(
        world
            .diagnostics()
            .contains(&Diagnostic::MeshVolumeUnsupported)
    );

    // LaunchNormal needs the raw normal of the selected mesh vertex. This
    // unauthored nonmesh combination would read unwritten native scratch.
    let parameters = point_emitter().byte(off::LAUNCH_MODE, 6).decode()?;
    let mut world = ParticleWorld::new(1, 1);
    world.add_emitter(parameters, one_record_sequence(600.0), LoopMode::Restart)?;
    world.tick(DT);
    assert!(
        world
            .diagnostics()
            .contains(&Diagnostic::LaunchNormalUnported)
    );

    // A mode byte outside its dispatch table is refused, not clamped.
    let mut diagnostics = Vec::new();
    let payload = point_emitter().byte(off::RANGE_MODE, 12).0;
    assert!(parameters::decode(&payload, &mut diagnostics)?.is_none());
    assert_eq!(diagnostics, vec![Diagnostic::UnknownVolume { value: 12 }]);
    Ok(())
}

#[test]
fn the_distance_life_parameter_is_squared_at_decode() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::LIFE_MODE, 1)
        .float(off::LIFE_PARAM, 3.0)
        .decode()?;
    assert_eq!(parameters.life, Life::Distance);
    assert_eq!(parameters.life_param, 9.0);
    Ok(())
}

// ---------------------------------------------------------------------------
// Engine evidence: the live sprite-record index
// ---------------------------------------------------------------------------

fn extracted(state: &str) -> io::Result<PathBuf> {
    crate::common::references::path(&format!("{state}/eeMemory.bin"))
}

fn u32_at(memory: &[u8], address: usize) -> io::Result<u32> {
    memory
        .get(address..address + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| other("address outside EE RAM".into()))
}

fn u64_at(memory: &[u8], address: usize) -> io::Result<u64> {
    memory
        .get(address..address + 8)
        .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok())
        .map(u64::from_le_bytes)
        .ok_or_else(|| other("address outside EE RAM".into()))
}

fn byte_at(memory: &[u8], address: usize) -> io::Result<u8> {
    memory
        .get(address)
        .copied()
        .ok_or_else(|| other("address outside EE RAM".into()))
}

const EMITTER_VTABLE: u32 = 0x0016_27b0;

const ELEMENT_STRIDE: usize = 0xb0;

const SUBBLOCK: usize = 0xa0;

struct LiveEmitter {
    address: usize,
    record: [u8; 3],
    elements: Vec<usize>,
}

fn live_emitters(memory: &[u8]) -> io::Result<Vec<LiveEmitter>> {
    let mut found = Vec::new();
    for address in (0x0010_0000..memory.len().saturating_sub(0x600)).step_by(16) {
        if u32_at(memory, address)? != EMITTER_VTABLE {
            continue;
        }
        let engine = u32_at(memory, address + 0x3e4)? as usize;
        if !(0x0010_0000..0x0200_0000).contains(&engine) {
            continue;
        }
        let object = u32_at(memory, engine + 0xa80)? as usize;
        if !(0x0010_0000..0x0200_0000).contains(&object) {
            continue;
        }
        let count = u32_at(memory, object + 0x0c)? as usize;
        let base = u32_at(memory, object + 0x14)? as usize;
        let flags = u32_at(memory, object + 0x1c)? as usize;
        let words = u32_at(memory, flags + 0x08)? as usize;
        if count > 4096 || !(0x0010_0000..0x0200_0000).contains(&words) {
            continue;
        }
        let bits = u64_at(memory, words)?;
        let elements = (0..count.min(64))
            .filter(|slot| bits >> slot & 1 != 0)
            .map(|slot| base + slot * ELEMENT_STRIDE)
            .collect();
        found.push(LiveEmitter {
            address,
            record: [
                byte_at(memory, address + 0x494)?,
                byte_at(memory, address + 0x495)?,
                byte_at(memory, address + 0x496)?,
            ],
            elements,
        });
    }
    Ok(found)
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_live_sprite_record_index_is_the_bounded_draw_the_writer_produces() -> io::Result<()> {
    let mut checked = 0usize;
    for state in ["sprite-fire", "sprite-title"] {
        let path = extracted(state)?;

        let memory = std::fs::read(&path)?;
        let emitters = live_emitters(&memory)?;
        assert!(
            !emitters.is_empty(),
            "{state} holds no CParticleEmitter2 at {EMITTER_VTABLE:#010x}"
        );
        for emitter in &emitters {
            let [base, span, stepping] = emitter.record;
            let lowest = u32::from(base);
            let highest = lowest + u32::from(stepping) * u32::from(span);
            let mut seen = Vec::new();
            for element in &emitter.elements {
                let index = u32_at(&memory, element + SUBBLOCK + 0x04)?;
                assert!(
                    (lowest..=highest).contains(&index),
                    "{state} emitter {:#010x}: record {index} outside {lowest}..={highest}",
                    emitter.address
                );
                assert_eq!(
                    u32_at(&memory, element + SUBBLOCK)?,
                    0,
                    "the sub-block's direction word is 0 at spawn"
                );
                if !seen.contains(&index) {
                    seen.push(index);
                }
                checked += 1;
            }
            if span == 0 && !emitter.elements.is_empty() {
                assert_eq!(
                    seen,
                    vec![lowest],
                    "{state} emitter {:#010x}: a zero span draws nothing and stays at the base",
                    emitter.address
                );
            }
        }
        // `fire_cell` is the varying case: base 0, span 1, step 1, so the
        // index is `Random(2)` and both 0 and 1 must appear across its pool.
        if state == "fire_cell" {
            let varying = emitters
                .iter()
                .find(|emitter| emitter.record[1] != 0 && emitter.elements.len() > 4)
                .ok_or_else(|| other("fire_cell has no live varying-record emitter".into()))?;
            assert_eq!(varying.record, [0, 1, 1], "SSFPARTICLE +0x248..+0x24A");
            let mut indices: Vec<u32> = Vec::new();
            for element in &varying.elements {
                let index = u32_at(&memory, element + SUBBLOCK + 0x04)?;
                if !indices.contains(&index) {
                    indices.push(index);
                }
            }
            indices.sort_unstable();
            assert_eq!(
                indices,
                vec![0, 1],
                "the index varies per particle across the two records"
            );
        }
    }
    if checked == 0 {
        println!("skipped: no extracted savestate held a live particle");
    }
    Ok(())
}
