use lycoris_engine::rng::{EngineRandom, TABLE_WORDS};

fn reference(seed: u32) -> ([u32; TABLE_WORDS], u32) {
    let mut ma = [0u32; TABLE_WORDS];
    ma[55] = seed;
    let (mut mj, mut mk) = (seed, 1u32);
    for i in 1..=54u32 {
        let ii = ((21u32.wrapping_mul(i)) % 55) as usize;
        ma[ii] = mk;
        let next = mj.wrapping_sub(mk);
        mj = mk;
        mk = next;
    }
    for _ in 0..3 {
        shuffle(&mut ma);
    }
    (ma, 55)
}

fn shuffle(ma: &mut [u32; TABLE_WORDS]) {
    for i in 1..=24usize {
        ma[i] = ma[i].wrapping_sub(ma[i + 31]);
    }
    for i in 25..=55usize {
        ma[i] = ma[i].wrapping_sub(ma[i - 24]);
    }
}

#[test]
fn init_random_matches_the_scatter_and_three_shuffles() -> std::io::Result<()> {
    for seed in [0u32, 1, 0x1234_5678, u32::MAX] {
        let (table, position) = EngineRandom::from_seed(seed).state();
        assert_eq!((table, position), reference(seed), "seed {seed:#x}");
    }
    Ok(())
}

#[test]
fn event_value_zero_masks_bit_31() -> std::io::Result<()> {
    let mut random = EngineRandom::from_seed(7);
    let mut mirror = EngineRandom::from_seed(7);
    for _ in 0..200 {
        let masked = random.next_event_value();
        assert_eq!(masked, mirror.draw() & 0x7fff_ffff);
        assert_eq!(masked >> 31, 0);
    }
    Ok(())
}

/// A restored checkpoint must be a state the engine could have been in.
#[test]
fn restore_refuses_an_impossible_cursor() -> std::io::Result<()> {
    let (table, position) = EngineRandom::from_seed(3).state();
    assert!(EngineRandom::from_state(table, position).is_ok());
    assert!(EngineRandom::from_state(table, 0).is_err());
    assert!(EngineRandom::from_state(table, 56).is_err());
    Ok(())
}
