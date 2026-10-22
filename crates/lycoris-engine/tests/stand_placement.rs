use lycoris_engine::trigger_entry::command_1c;

#[test]
fn command_1c_reads_one_word_only_for_the_first_two_arms() {
    let none = command_1c(0, &[0xdead_beef]);
    assert_eq!(none.words, 0);
    assert_eq!(none.map, None);
    assert_eq!(none.stand, None);

    let stand = command_1c(2, &[0x0001_0000]);
    assert_eq!(stand.words, 1);
    assert_eq!(stand.map, None);
    assert_eq!(stand.stand, Some(1));
    assert!(!stand.abstraction);

    let map = command_1c(1, &[0x0001_01F8]);
    assert_eq!(map.words, 1);
    assert_eq!(map.map, Some(0x01F8));
    assert_eq!(map.stand, None);

    let both = command_1c(3, &[0x0003_01F8]);
    assert_eq!(both.map, Some(0x01F8));
    assert_eq!(both.stand, Some(3));
}

#[test]
fn the_saved_quads_follow_the_first_word_and_carry_w_one() {
    let decoded = command_1c(
        2 | 4 | 8,
        &[
            0x0002_0000,
            1.0f32.to_bits(),
            2.0f32.to_bits(),
            3.0f32.to_bits(),
            4.0f32.to_bits(),
            5.0f32.to_bits(),
            6.0f32.to_bits(),
        ],
    );
    assert_eq!(decoded.words, 7);
    assert_eq!(decoded.stand, Some(2));
    assert_eq!(decoded.position, Some([1.0, 2.0, 3.0, 1.0]));
    assert_eq!(decoded.rotation, Some([4.0, 5.0, 6.0, 1.0]));
}
