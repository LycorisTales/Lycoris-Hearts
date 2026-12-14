use lycoris_engine::particles::parameters::{self, EmitterParameters, Life};
use lycoris_engine::particles::pool::{DropReason, Pool};
use lycoris_engine::particles::random::{DrawCounts, ParticleRandom};
use lycoris_engine::particles::spawn;
use lycoris_engine::particles::step::{self, DeathCause};
use lycoris_engine::particles::{MeshVolume, MeshVolumeRecord, ParticleEvent, ParticleWorld};
use lycoris_engine::{
    animation_driver::{ActorPose, TrackParticleWrite},
    world::map_particles::ParticleWrite,
};
use lycoris_formats::fisp::{LoopMode, SpriteRecord};
use std::io;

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
// Synthetic particle record payloads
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
fn radial_birth_uses_all_six_blocks_in_rng_order() -> io::Result<()> {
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

#[test]
fn moving_emitter_spreads_a_batch_and_inherits_velocity_in_world_space() -> io::Result<()> {
    use lycoris_engine::particles::math::IDENTITY;
    let params = point_emitter()
        .float(off::RATE, 0.)
        .byte(off::MOTION_OFFSET_ENABLE, 1)
        .float(off::MOTION_OFFSET, 0.5)
        .byte(off::VELOCITY_INHERIT_ENABLE, 1)
        .float(off::VELOCITY_INHERIT, 0.25)
        .byte(off::SPREAD_BIRTHS, 1)
        .decode()?;
    let mut world = ParticleWorld::new(1, 2);
    let id = world.add_emitter(params, vec![], LoopMode::Restart)?;
    let mut emitter = IDENTITY;
    let mut engine = IDENTITY;
    engine[3][0] = 100.;
    emitter[3][0] = 110.;
    world.set_live_frame(id, emitter, Some(engine));
    world.tick(DT);
    world.emit_now(id, 1, None);
    let first = world.live(0).next().unwrap();
    assert_eq!(world.engines[0].pool.position[first][0], 10.);
    assert_eq!(world.engines[0].pool.velocity[first][0], 0.);
    let saved = world.clone();
    for _ in 0..2 {
        world = saved.clone();
        emitter[3][0] = 118.;
        world.set_live_frame(id, emitter, Some(engine));
        world.tick(DT * 2.);
        assert_eq!(world.emit_now(id, 4, None), 4);
        let mut positions = Vec::new();
        for slot in world.live(0).filter(|&s| s != first) {
            positions.push(world.engines[0].pool.position[slot][0]);
            assert_eq!(world.engines[0].pool.velocity[slot][0], 60.);
        }
        positions.sort_by(f32::total_cmp);
        assert_eq!(positions, [14., 16., 18., 20.]);
    }
    Ok(())
}

#[test]
fn texture_countdown_crosses_zero_on_each_fifth_update() -> io::Result<()> {
    let mut world = ParticleWorld::new(1, 2);
    let params = point_emitter().float(off::RATE, 0.).decode()?;
    let sequence = (0..3).flat_map(|_| one_record_sequence(5.)).collect();
    let emitter = world.add_emitter(params, sequence, LoopMode::Restart)?;
    assert_eq!(world.emit_now(emitter, 1, None), 1);
    let slot = world.live(0).next().unwrap();
    for tick in 1..=15 {
        world.tick(DT);
        let pool = &world.engines[0].pool;
        assert_eq!(pool.frame[slot], (tick / 5) % 3, "update {tick}");
        assert_eq!(pool.loop_count[slot], tick / 15);
    }
    Ok(())
}

#[test]
fn fractional_emission_rounds_each_update_before_spending_credit() -> io::Result<()> {
    // All values here are nonnegative. Compute each operation in higher
    // precision and take the largest single-precision value no greater than it.
    fn round_down(value: f64) -> f32 {
        let nearest = value as f32;
        if f64::from(nearest) > value {
            nearest.next_down()
        } else {
            nearest
        }
    }

    let mut world = ParticleWorld::new(1, 2);
    let dt = 0.1_f32;
    let rates = [1.0_f32, 2.25];
    for rate in rates {
        let params = point_emitter().float(off::RATE, rate).decode()?;
        world.add_emitter(params, Vec::new(), LoopMode::Restart)?;
    }
    let increments = rates.map(|rate| round_down(f64::from(rate) * f64::from(dt)));
    let mut credit = [0.0_f32; 2];
    let mut age = 0.0_f32;
    for tick in 1..=4096 {
        world.tick(dt);
        age = round_down(f64::from(age) + f64::from(dt));
        for (i, emitter) in world.emitters.iter().enumerate() {
            let sum = round_down(f64::from(credit[i]) + f64::from(increments[i]));
            credit[i] = sum.fract();
            assert_eq!(emitter.age, age, "age at update {tick}");
            assert_eq!(emitter.accumulator, credit[i], "credit at update {tick}");
        }
        // Ten rounded additions of 0.1 fall just short of the first birth.
        if tick == 10 || tick == 11 {
            assert_eq!(world.engines[0].pool.live(), tick - 10);
        }
    }
    Ok(())
}

#[test]
fn filtered_mesh_counts_only_eligible_records_before_selecting_a_vertex() -> io::Result<()> {
    let params = point_emitter()
        .byte(off::RANGE_MODE, 11)
        .byte(0x1d4, 1)
        .decode()?;
    let mut mesh = MeshVolume {
        records: (1..=3)
            .map(|i| MeshVolumeRecord {
                flags: 0,
                positions: vec![[i as f32, 0., 0.]],
                normals: vec![[0., 1., 0.]],
            })
            .collect(),
        object: None,
    };
    let mut rng = ParticleRandom::new(0, 7);
    let sample = |mesh: &MeshVolume, rng: &mut ParticleRandom| {
        spawn::begin_with_mesh(
            &params,
            &Default::default(),
            &Default::default(),
            Some(mesh),
            rng,
            &mut Vec::new(),
        )
    };
    assert!(matches!(
        sample(&mesh, &mut rng),
        spawn::SpawnOutcome::Abandoned(_)
    ));
    assert_eq!(rng.take_counts(), DrawCounts::default());
    mesh.records[1].flags = 4;
    let spawn::SpawnOutcome::Ready { local, .. } = sample(&mesh, &mut rng) else {
        panic!("missing selected mesh")
    };
    assert_eq!(local[0], 2.);
    assert_eq!(rng.take_counts(), DrawCounts { fast: 3, knuth: 1 });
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
        specified_camera: false,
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

// ---------------------------------------------------------------------------
// Birth attenuation: channel flags, distance and the local +Y cone.
// ---------------------------------------------------------------------------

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
        specified_camera: false,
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
fn full_pool_stops_the_batch_after_one_failed_volume() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::RANGE_MODE, 1)
        .word(off::POOL_SIZE, 1)
        .decode()?;
    let mut world = ParticleWorld::new(17, 19);
    let id = world.add_emitter(parameters, Vec::new(), LoopMode::Restart)?;
    assert_eq!(world.emit_now(id, 1, None), 1);
    let mut single = world.clone();
    assert_eq!(world.emit_now(id, 10, None), 0);
    assert_eq!(single.emit_now(id, 1, None), 0);
    assert_eq!(world.random().parts(), single.random().parts());
    assert_eq!(world.report().events.len(), 2);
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

// ---------------------------------------------------------------------------
// RNG budget per emitter per tick
// ---------------------------------------------------------------------------

#[test]
fn command_ranges_and_repeating_noise_only_advance_the_vector_register() -> io::Result<()> {
    let mut payload = point_emitter()
        .byte(off::KIND, 5)
        .byte(off::RENDERER, 3)
        .float(off::RATE, 0.)
        .word(0x240, 13)
        .word(0x244, 0x250);
    for op in (32..=41).chain([16, 20, 19]) {
        payload.0.extend_from_slice(&[op, 0, 0, 0]);
        for _ in 0..4 {
            payload.0.extend_from_slice(&1f32.to_le_bytes());
        }
    }
    let params = payload.decode()?;
    let (mut table, fast) = lycoris_engine::rng::EngineRandom::startup(17, None, true);
    let mut world = ParticleWorld::with_shared_random(fast);
    let emitter = world.add_emitter(params, Vec::new(), LoopMode::Restart)?;
    assert_eq!(world.emit_now_with_random(emitter, 1, None, &mut table), 1);
    let before = table.state();
    let mut vector = table.vector_state();
    for count in [33, 4] {
        world.tick_with_random(DT, &mut table);
        for _ in 0..count {
            vector = ((vector << 1) | (((vector >> 4) ^ (vector >> 22)) & 1)) & 0x7f_ffff;
        }
        assert_eq!(table.vector_state(), vector);
        assert_eq!(table.state(), before);
        assert_eq!(world.random().parts().0.seed(), fast);
    }
    payload.0.pop();
    assert!(payload.decode().is_err());
    Ok(())
}

#[test]
fn three_dimensional_sprite_samples_independent_axis_even_at_zero_spread() -> io::Result<()> {
    let p = point_emitter()
        .byte(off::RENDERER, 6)
        .byte(off::ROTATION_MODE, 1)
        .byte(off::ROTATION_SPEED_MODE, 1)
        .byte(off::SCALE_MODE, 2)
        .byte(off::SCALE_SPEED_MODE, 2)
        .byte(0x24c, 1)
        .float(0x238, 3.)
        .float(0x23c, 0.875)
        .decode()?;
    let mut rng = ParticleRandom::new(0, 7);
    let result = spawn::finish(
        &p,
        &Default::default(),
        [0.; 4],
        [0.; 4],
        &mut rng,
        &mut Vec::new(),
    );
    assert_eq!(result.rotation_speed[1], 0.875);
    assert_eq!(rng.take_counts(), DrawCounts { fast: 5, knuth: 0 });
    assert_eq!(spawn::spawn_fast_draws(&p), 5);
    Ok(())
}

#[test]
fn sprite_line_keeps_record_draw_but_skips_uninstalled_transform_ranges() -> io::Result<()> {
    let p = point_emitter()
        .byte(off::RENDERER, 4)
        .byte(off::SCALE_SPEED_MODE, 1)
        .byte(off::RECORD_SPAN, 2)
        .decode()?;
    let mut rng = ParticleRandom::new(0, 7);
    spawn::finish(
        &p,
        &Default::default(),
        [0.; 4],
        [0.; 4],
        &mut rng,
        &mut Vec::new(),
    );
    assert_eq!(rng.take_counts(), DrawCounts { fast: 0, knuth: 1 });
    Ok(())
}

#[test]
fn one_tick_of_one_emitter_spends_the_stated_budget() -> io::Result<()> {
    // 120/s at 1/60 s is exactly two spawns per tick.
    let parameters = point_emitter()
        .byte(off::RANGE_MODE, 1) // box: 3 LCG + 3 Knuth
        .byte(off::COLOUR_MODE, 1) // 4 LCG; the colour-speed mode stays constant
        .byte(off::LAUNCH_MODE, 1) // 3 LCG
        .byte(off::ACCEL_MODE, 2) // none
        .vector(off::EXTENT, [1.0, 1.0, 1.0, 0.0])
        .byte(off::RENDERER, 3)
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
fn culled_stream_preserves_pool_and_leaves_room_for_the_next_engine() -> io::Result<()> {
    let parameters = point_emitter().word(off::POOL_SIZE, 1).decode()?;
    let mut world = ParticleWorld::new(11, 12);
    for _ in 0..2 {
        world.add_emitter(parameters.clone(), Vec::new(), LoopMode::Restart)?;
    }
    world.tick(DT);
    let mut rows = Vec::new();
    world.engines[0].clip_out.culled = true;
    world.world_sprite_elements(1, &mut rows);
    assert_eq!(rows[0].engine, 1);
    world.engines[0].clip_out.culled = false;
    world.world_sprite_elements(1, &mut rows);
    assert_eq!(rows[0].engine, 0);
    Ok(())
}

#[test]
fn three_point_stream_vertices_keep_their_history_and_restore_it() -> io::Result<()> {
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

/// Renderer 1 builds the dot renderer's class, so its stream is the head and
/// its `connection - 1` tails, head
/// first, which the line renderer strings into one LINESTRIP.
#[test]
fn a_line_strip_engine_publishes_its_head_then_its_tails() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::RENDERER, 1)
        .byte(off::CONNECTION, 3)
        .word(off::POOL_SIZE, 1)
        .float(off::LIFE_PARAM, 100.0)
        .vector(off::LAUNCH_BASE, [60.0, 0.0, 0.0, 0.0])
        .decode()?;
    let mut world = ParticleWorld::new(11, 12);
    world.add_emitter(parameters, Vec::new(), LoopMode::Restart)?;
    world.engines[0].matrix[3][0] = 10.0;
    world.tick(DT);
    world.tick(DT);
    let mut stream = Vec::new();
    world.world_sprite_elements(20, &mut stream);
    assert_eq!(
        stream
            .iter()
            .map(|p| (p.slot, p.position[0]))
            .collect::<Vec<_>>(),
        [(0, 12.0), (0, 11.0), (0, 10.0)]
    );
    Ok(())
}

/// A renderer-5 element's quad lane w is one fast draw `size + range * r -
/// 0.5 * range` (particle record `+0x1D6` = 1), taken after the two scale draws
/// and before the angle speed's.
#[test]
fn a_filter_sprite_birth_draws_its_size_between_scale_and_angle_speed() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::RENDERER, 5)
        .byte(off::SCALE_MODE, 1)
        .float(off::SCALE, 1.0)
        .float(off::SCALE_RANGE, 0.5)
        .byte(off::ROTATION_SPEED_MODE, 1)
        .float(off::ROTATION_SPEED_RANGE, 1.0)
        .byte(off::FILTER_SIZE_MODE, 1)
        .float(off::FILTER_SIZE, 6.0)
        .float(off::FILTER_SIZE_RANGE, 2.0)
        .float(off::FILTER_UV_SCALE, 0.75)
        .decode()?;
    assert_eq!(parameters.filter.uv_scale, 0.75);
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
    let mut reference = ReferenceLcg(41);
    let scale_x = reference.ranged(1.0, 0.5);
    let scale_y = reference.ranged(1.0, 0.5);
    let size = reference.ranged(6.0, 2.0);
    let theta_speed = reference.ranged(0.0, 1.0);
    assert_eq!(
        spawned.rotation.map(f32::to_bits),
        [0.0, scale_x, scale_y, size].map(f32::to_bits)
    );
    assert_eq!(spawned.rotation_speed[0].to_bits(), theta_speed.to_bits());
    assert_eq!(random.take_counts(), DrawCounts { fast: 4, knuth: 0 });
    assert_eq!(spawn::spawn_fast_draws(&parameters), 4);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    Ok(())
}

/// Every texture element's birth zeroes lane w before the filter-size block,
/// so a size mode that installs no setter leaves it at zero, not at the lane
/// the slot's previous element had; mode 0 overwrites it with the filter size.
#[test]
fn a_filter_sprite_without_a_size_setter_clears_its_slots_lane_w() -> io::Result<()> {
    let lane_after_birth = |mode: u8| -> io::Result<f32> {
        let parameters = point_emitter()
            .byte(off::RENDERER, 5)
            .word(off::POOL_SIZE, 1)
            .float(off::LIFE_PARAM, 100.0)
            .byte(off::FILTER_SIZE_MODE, mode)
            .float(off::FILTER_SIZE, 6.0)
            .decode()?;
        let mut world = ParticleWorld::new(11, 12);
        world.add_emitter(parameters, one_record_sequence(600.0), LoopMode::Restart)?;
        world.engines[0].pool.rotation[0][3] = 7.5;
        for _ in 0..4 {
            if world.engines[0].pool.live() == 1 {
                break;
            }
            world.tick(DT);
        }
        assert_eq!(world.engines[0].pool.live(), 1);
        Ok(world.engines[0].pool.rotation[0][3])
    };
    assert_eq!(lane_after_birth(2)?, 0.0);
    assert_eq!(lane_after_birth(0)?, 6.0);
    Ok(())
}

/// Authored life 5 asks an extend-life callback that is never installed: the
/// arm returns at its null test, so the element outlives any life parameter
/// and the world has nothing to report.
#[test]
fn a_callback_life_element_never_dies_of_its_life_and_reports_nothing() -> io::Result<()> {
    let parameters = point_emitter()
        .byte(off::LIFE_MODE, 5)
        .float(off::LIFE_PARAM, 2.0 * DT)
        .float(off::RATE, 60.0)
        .word(off::POOL_SIZE, 4)
        .decode()?;
    assert_eq!(parameters.life, Life::Callback);
    let mut world = ParticleWorld::new(11, 12);
    world.add_emitter(parameters, one_record_sequence(600.0), LoopMode::Restart)?;
    assert!(world.diagnostics().is_empty(), "{:?}", world.diagnostics());
    for _ in 0..8 {
        let events = world.tick(DT).events.clone();
        let died = events
            .iter()
            .filter(|event| matches!(event, ParticleEvent::Died { .. }))
            .count();
        assert_eq!(died, 0, "{events:?}");
    }
    assert_eq!(world.engines[0].pool.live(), 4);
    Ok(())
}

#[test]
fn moving_sphere_uses_world_motion_and_the_engine_local_centre() -> io::Result<()> {
    use lycoris_engine::particles::{
        deflector::{Deflector, Shape},
        math::IDENTITY,
    };
    let mut params = point_emitter().float(off::RATE, 0.).decode()?;
    let mut engine = IDENTITY;
    engine[3][0] = 100.;
    params.deflectors.push(Deflector::new(
        1,
        Shape::Sphere { radius: 3. },
        0.,
        0.,
        engine,
    ));
    let mut world = ParticleWorld::new(1, 2);
    world.add_emitter(params, vec![], LoopMode::Restart)?;
    world.set_live_frame(0, IDENTITY, Some(engine));
    world.tick(DT);
    let saved = world.clone();
    for shift in [0., 1.] {
        world = saved.clone();
        let collider = &mut world.emitters[0].parameters.deflectors[0];
        collider.world[3][0] += shift;
        world.emit_now(0, 1, Some([104., 0., 0.]));
        let slot = world.live(0).next().unwrap();
        world.engines[0].pool.velocity[slot][0] = -120.;
        world.tick(DT);
        let pool = &world.engines[0].pool;
        assert!((pool.position[slot][0] - (shift + 3.)).abs() < 0.0001);
        assert!((pool.velocity[slot][0] - 60. * shift).abs() < 0.001);
        assert_eq!(pool.travel[slot][3], DT);
    }
    Ok(())
}

#[test]
fn finite_plane_projects_hits_and_leaves_outside_particles_alone() -> io::Result<()> {
    use lycoris_engine::particles::{
        deflector::{Deflector, Shape},
        math::IDENTITY,
    };
    let mut params = point_emitter().float(off::RATE, 0.).decode()?;
    params.deflectors.push(Deflector::new(
        1,
        Shape::Plane {
            half_width: 2.,
            half_depth: 2.,
        },
        0.,
        0.5,
        IDENTITY,
    ));
    let mut world = ParticleWorld::new(1, 2);
    world.add_emitter(params, vec![], LoopMode::Restart)?;
    for x in [0., 4.] {
        world.emit_now(0, 1, Some([x, -1., 0.]));
    }
    let pool = &mut world.engines[0].pool;
    for slot in pool.live_slots().collect::<Vec<_>>() {
        pool.velocity[slot][1] = 120.;
    }
    world.tick(DT);
    let pool = &world.engines[0].pool;
    assert_eq!(pool.live(), 2);
    for slot in pool.live_slots() {
        let inside = pool.position[slot][0] == 0.;
        assert_eq!(pool.position[slot][1], if inside { 0. } else { 1. });
        assert_eq!(pool.velocity[slot][1], if inside { -60. } else { 120. });
    }
    Ok(())
}

#[test]
fn connected_pool_takes_bounded_substeps_and_emits_only_once() -> io::Result<()> {
    for (frames, steps) in [(0.5, 1), (2., 2), (3.5, 3), (6., 4)] {
        let mut world = ParticleWorld::new(1, 2);
        let p = point_emitter().byte(off::CONNECTION, 3).decode()?;
        world.add_emitter(p, vec![], LoopMode::Restart)?;
        world.emit_now(0, 1, None);
        let slot = world.live(0).next().unwrap();
        world.engines[0].pool.velocity[slot][0] = 60.;
        let emitted = world
            .tick(frames * DT)
            .events
            .iter()
            .filter(|e| matches!(e, ParticleEvent::Born { .. }))
            .count();
        assert_eq!(emitted, frames as usize);
        assert_eq!(world.engines[0].pool.position[slot][0], steps as f32);
        assert_eq!(world.engines[0].drawn_count, 3 * (emitted as u32 + 1));
    }
    Ok(())
}

#[test]
fn stopped_emitter_waits_for_last_draw_or_deadline_and_preserves_a_shared_pool() -> io::Result<()> {
    for shared in [false, true] {
        let mut world = ParticleWorld::new(1, 2);
        let params = point_emitter()
            .byte(off::CONNECTION, 1)
            .byte(off::EMITTER_LIFE_ENABLE, 1)
            .float(off::EMITTER_LIFE, DT * 2.)
            .float(off::EMITTER_LIFE + 4, 0.05)
            .decode()?;
        world.add_emitter(params, vec![], LoopMode::Restart)?;
        if shared {
            let mut other = point_emitter().float(off::RATE, 0.).decode()?;
            other.together = true;
            let id = world.add_emitter(other, vec![], LoopMode::Restart)?;
            world.attach(id, 0)?;
        }
        world.tick(DT);
        world.tick(DT);
        assert!(world.emitters[0].alive);
        assert_eq!(world.live_elements(), 1);
        world.tick(DT);
        assert!(!world.emitters[0].alive);
        assert_eq!(world.emit_now(0, 1, None), 0);
        assert_eq!(world.live_elements(), usize::from(shared));
    }
    Ok(())
}

/// The emitter's Run advances the age, then returns (or deletes the emitter)
/// once it reaches its life, before the rate clock's Random(10000). The Run
/// that crosses the life draws nothing and emits nothing.
#[test]
fn an_expiring_emitter_neither_draws_nor_emits_on_its_last_run() -> io::Result<()> {
    let parameters = point_emitter()
        .float(off::RATE, 120.0)
        .float(off::RATE_PERCENT, 50.0)
        .byte(off::EMITTER_LIFE_ENABLE, 1)
        .float(off::EMITTER_LIFE, DT)
        .float(off::EMITTER_LIFE + 4, DT)
        .decode()?;
    let mut world = ParticleWorld::new(0xDEAD_BEEF, 5);
    world.add_emitter(parameters, one_record_sequence(600.0), LoopMode::Restart)?;
    let report = world.tick(DT);
    assert_eq!(report.draws, DrawCounts::default());
    assert!(
        !report
            .events
            .iter()
            .any(|event| matches!(event, ParticleEvent::Born { .. }))
    );
    Ok(())
}
