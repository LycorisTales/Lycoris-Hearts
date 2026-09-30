use lycoris_engine::particles::ParticleWorld;
use lycoris_engine::particles::parameters::{self, offsets};
use lycoris_formats::fisp::{LoopMode, SpriteRecord};
use std::io;

fn point(connection: u8, life_seconds: f32) -> io::Result<ParticleWorld> {
    let mut bytes = vec![0u8; parameters::PAYLOAD_BYTES];
    bytes[offsets::VERSION] = parameters::VERSION;
    bytes[offsets::CONNECTION] = connection;
    bytes[offsets::POOL_SIZE..offsets::POOL_SIZE + 4].copy_from_slice(&8u32.to_le_bytes());
    bytes[offsets::LIFE_PARAM..offsets::LIFE_PARAM + 4]
        .copy_from_slice(&life_seconds.to_bits().to_le_bytes());
    bytes[offsets::RATE_PERCENT..offsets::RATE_PERCENT + 4]
        .copy_from_slice(&100.0f32.to_bits().to_le_bytes());
    let mut diagnostics = Vec::new();
    let parameters = parameters::decode(&bytes, &mut diagnostics)?
        .ok_or_else(|| io::Error::other(format!("synthetic particle refused: {diagnostics:?}")))?;
    let mut world = ParticleWorld::new(1, 1);
    world.add_emitter(
        parameters,
        vec![SpriteRecord {
            p0: [-1.0, -1.0, 0.0, 600.0],
            p1: [1.0, 1.0, 0.0, 0.0],
            st0: [0.0, 0.0, 0.0, 1.0],
            st1: [1.0, 1.0, 0.0, 1.0],
            rgba: [1.0; 4],
        }],
        LoopMode::Restart,
    )?;
    Ok(world)
}

const DT: f32 = f32::from_bits(0x3c88_8889);

#[test]
fn procedure_count_precedes_life_death_and_zero_sync_preserves_it() -> io::Result<()> {
    let mut world = point(2, 0.0)?;
    assert_eq!(world.any_drawn_for_emitters(&[0]), Some(false));
    assert_eq!(world.emit_now(0, 1, None), 1);
    world.tick(DT);

    assert_eq!(world.engines[0].drawn_count, 2);
    assert_eq!(world.engines[0].pool.live(), 0);
    assert_eq!(world.any_drawn_for_emitters(&[0]), Some(true));

    let saved = world.clone();
    world.tick(0.0);
    assert_eq!(world.engines[0].drawn_count, 2);
    world.tick(DT);
    assert_eq!(world.engines[0].drawn_count, 0);
    assert_eq!(world.any_drawn_for_emitters(&[0]), Some(false));
    world = saved;
    assert_eq!(world.any_drawn_for_emitters(&[0]), Some(true));
    Ok(())
}

#[test]
fn unanswered_binding_and_shared_engine_cannot_settle_early() -> io::Result<()> {
    let mut world = point(1, 10.0)?;
    assert_eq!(world.any_drawn_for_emitters(&[99]), None);
    assert_eq!(world.any_drawn_for_emitters(&[0, 99]), None);
    world.emit_now(0, 1, None);
    world.tick(DT);
    assert_eq!(world.any_drawn_for_emitters(&[99, 0]), Some(true));
    assert_eq!(world.any_drawn_for_emitters(&[0, 0]), Some(true));
    Ok(())
}

#[test]
fn shared_engine_counts_each_particles_own_emitter_connection() -> io::Result<()> {
    let mut world = point(1, 10.0)?;
    let mut bytes = vec![0u8; parameters::PAYLOAD_BYTES];
    bytes[offsets::VERSION] = parameters::VERSION;
    bytes[offsets::CONNECTION] = 3;
    bytes[offsets::TOGETHER] = 1;
    bytes[offsets::POOL_SIZE..offsets::POOL_SIZE + 4].copy_from_slice(&8u32.to_le_bytes());
    bytes[offsets::LIFE_PARAM..offsets::LIFE_PARAM + 4]
        .copy_from_slice(&10.0f32.to_bits().to_le_bytes());
    let partner = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("together emitter refused"))?;
    assert_eq!(
        world.add_emitter(partner, Vec::new(), LoopMode::Restart)?,
        1
    );
    world.attach(1, 0)?;
    assert_eq!(world.emitters[0].engine, world.emitters[1].engine);
    assert_eq!(world.emit_now(0, 1, None), 1);
    assert_eq!(world.emit_now(1, 1, None), 1);
    world.tick(DT);
    assert_eq!(
        world.engines[0].drawn_count, 4,
        "one plus three stream vertices"
    );
    Ok(())
}
