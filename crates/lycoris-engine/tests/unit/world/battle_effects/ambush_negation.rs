// USA State_AttachPartyStart 0x3D1F74..3D1FE4 reads the s16 revision+4E that
// only GuardBackAttack (special-effect type 0x73, BtlStart 0x2E6794) writes.

#[test]
fn ambush_negation_sums_type_73_words_and_takes_one_random_100() {
    // Divine Earring is 0x2073 with value 100; Leprechaun's 0x2074 is a marker.
    assert_eq!(guard_back_attack_revision([(0x2073, 100), (0x2074, 55)]), 100);
    assert_eq!(guard_back_attack_revision([(0x2074, 100)]), 0);
    // `sh` keeps the low half: 0x0001_0005 adds 5 and 0xFFFF_FFF6 adds -10.
    assert_eq!(
        guard_back_attack_revision([(0xc073, 0x0001_0005), (0x2073, 0xffff_fff6), (0x2073, 100)]),
        95
    );
    assert_eq!(guard_back_attack_revision([(0x2073, 0x7fff), (0x2073, 1)]), i16::MIN);

    let mut expected = EngineRandom::from_seed(0x1234);
    let roll = expected.draw_modulo(100) as i32;
    // `sltu`: a roll equal to the sum fails, and a negative sum always passes.
    for (rate, negated) in [(roll, false), (roll + 1, true), (0, false), (-1, true)] {
        let mut random = EngineRandom::from_seed(0x1234);
        assert_eq!(ambush_negated(&mut random, rate), negated);
        assert_eq!(random, expected);
    }
}
