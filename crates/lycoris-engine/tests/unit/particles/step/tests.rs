use super::*;

fn record(ticks: f32) -> SpriteRecord {
    SpriteRecord {
        p0: [0.0, 0.0, 0.0, ticks],
        p1: [0.0; 4],
        st0: [0.0; 4],
        st1: [0.0; 4],
        rgba: [0.0; 4],
    }
}

/// The texture-procedure walk loops while the clock is `<= 0`, adding
/// `0x3C888889` times the record's frame count per step, with no step bound.
/// Thirty frames of frame time over two one-frame records walk fifteen loops.
#[test]
fn a_long_frame_walks_every_record_it_covers() {
    let mut pool = Pool::new(1).unwrap();
    let slot = pool.allocate().unwrap();
    pool.frame[slot] = 0;
    pool.frame_time[slot] = 0.0;
    pool.frame_reversed[slot] = false;
    pool.loop_count[slot] = 0;
    let sequence = [record(1.0), record(1.0)];
    step_texture(
        &mut pool,
        slot,
        30.0 * FRAME_DT,
        &sequence,
        LoopMode::Restart,
        Life::Never,
        0.0,
    );
    assert!(pool.frame_time[slot] > 0.0);
    assert!(pool.loop_count[slot] >= 14);
}
