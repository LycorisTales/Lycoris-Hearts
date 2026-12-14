use super::EngineRandom;
use std::io;

#[test]
fn startup_assigns_two_table_words_and_keeps_vector_draws_independent() {
    let (mut random, fast) = EngineRandom::startup(17, None, true);
    assert_eq!(fast, 0x0115_145b);
    assert_eq!(random.vector_state(), 0x0044_5d76);
    assert_eq!(random.state().1, 2);
    let (other, explicit) = EngineRandom::startup(17, Some(12), false);
    assert_eq!(explicit, 12);
    assert_eq!(random, other);
    let _ = random.vector_unit();
    assert_eq!(random.vector_state(), 0x0008_baec);
    assert_eq!(random.draw(), 0xcf0e_d26b);
}

#[test]
fn float_draw_advances_the_integer_table_with_an_unsigned_conversion() -> io::Result<()> {
    let mut table = [0; super::TABLE_WORDS];
    table[2] = 1;
    table[3] = 0x8000_0001;
    table[4] = u32::MAX;
    let mut random = EngineRandom::from_state(table, 1)?;
    assert_eq!(random.draw_float().to_bits(), 0x2f80_0001);
    assert_eq!(random.draw_float().to_bits(), 0x3f00_0001);
    assert_eq!(random.draw_float().to_bits(), 0x3f80_0000);
    assert_eq!(random.state(), (table, 4));
    Ok(())
}

#[test]
fn float_and_modulo_draws_share_seeded_state_and_zero_modulo_does_not_advance() {
    let mut random = EngineRandom::from_seed(0xdead_beef);
    let mut mirror = random.clone();
    assert_eq!(random.draw_modulo(0), 0);
    assert_eq!(random.state(), mirror.state());
    for _ in 0..120 {
        let _ = random.draw_float();
        let _ = mirror.draw();
        assert_eq!(random.draw_modulo(100), mirror.draw() % 100);
        assert_eq!(random.state(), mirror.state());
    }
}

#[test]
fn float_draw_converts_the_word_before_scaling() {
    for (seed, bits) in [(0, 0x3f44_8755), (57, 0x3d5e_ae54)] {
        let mut rng = crate::rng::EngineRandom::from_seed(seed);
        assert_eq!(rng.draw_float().to_bits(), bits);
        assert_eq!(rng.state().1, 1);
    }
}
