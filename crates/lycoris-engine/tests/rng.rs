use lycoris_engine::rng::{EngineRandom, TABLE_WORDS, boot_seed};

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
fn slot_zero_is_never_touched() -> std::io::Result<()> {
    let mut random = EngineRandom::from_seed(0xdead_beef);
    let (before, _) = random.state();
    assert_eq!(before[0], 0);
    for _ in 0..(TABLE_WORDS * 4) {
        let _ = random.draw();
    }
    let (after, _) = random.state();
    assert_eq!(after[0], 0);
    Ok(())
}

#[test]
fn the_cursor_cycles_one_to_fifty_five() -> std::io::Result<()> {
    let seed = 0x0953_4c85;
    let mut random = EngineRandom::from_seed(seed);
    let (mut table, _) = reference(seed);
    for cycle in 0..2 {
        shuffle(&mut table);
        for (index, expected) in table.iter().enumerate().take(56).skip(1) {
            assert_eq!(random.draw(), *expected, "cycle {cycle} index {index}");
        }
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

#[test]
fn boot_seed_is_the_timer_chain() -> std::io::Result<()> {
    assert_eq!(boot_seed(0), 0x0953_4C85u32.wrapping_add(0x0CAD));
    for count in [1u32, 12345, 0xffff_ffff] {
        assert_eq!(
            boot_seed(count),
            count
                .wrapping_add(1)
                .wrapping_mul(0x0953_4C85)
                .wrapping_add(0x0CAD)
        );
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

#[test]
fn the_legacy_lcg_is_not_this_generator() -> std::io::Result<()> {
    let mut lcg = 0u32;
    let mut random = EngineRandom::from_seed(0);
    let mut agreements = 0;
    for _ in 0..64 {
        lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        if lcg == random.draw() {
            agreements += 1;
        }
    }
    assert_eq!(agreements, 0, "the two generators must not be confused");
    Ok(())
}
