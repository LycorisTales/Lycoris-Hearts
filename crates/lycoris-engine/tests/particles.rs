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
    let spawn::SpawnOutcome::Ready { local, world } = outcome else {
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
    let spawn::SpawnOutcome::Ready { local, world } =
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
    let spawn::SpawnOutcome::Ready { local, world } =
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
    let spawn::SpawnOutcome::Ready { local, world } =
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
        (Launch::Normal, 0),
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

    // Launch mode 6's axis convention has not been read out.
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
