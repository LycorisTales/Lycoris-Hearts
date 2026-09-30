use lycoris_engine::trigger_entry::{ABSTRACTION_STAND_BASE, EntryContext, command_1c};

#[test]
fn the_entry_context_word_packs_the_map_low_and_the_stand_high() {
    let mut context = EntryContext::default();
    context.set_stand(1);
    assert_eq!(context.word, 1 << 10);
    context.set_map(504);
    // The console's own `401_01 - Jack Position.p2s` holds 0x05F8 here.
    assert_eq!(context.word, 0x05F8);
    assert_eq!(context.map(), 504);
    assert_eq!(context.stand(), 1);
    // Six bits, so 63 is the largest stand the halfword can carry.
    context.set_stand(0x41);
    assert_eq!(context.stand(), 1, "0x41 & 0x3F");
    assert_eq!(context.map(), 504, "the low ten bits are untouched");
}

#[test]
fn an_untouched_entry_context_is_not_written() {
    let context = EntryContext::default();
    assert!(!context.written);
    assert_eq!(context.stand(), 0);
    assert_eq!(context.position, [0.0; 4]);
    let mut written = EntryContext::default();
    written.set_stand(3);
    assert!(written.written);
}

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
fn a_stand_number_of_a_thousand_or_more_is_an_abstraction_row() {
    assert_eq!(ABSTRACTION_STAND_BASE, 1000);
    let low = command_1c(2, &[(ABSTRACTION_STAND_BASE - 1) << 16]);
    assert!(!low.abstraction);
    let high = command_1c(2, &[ABSTRACTION_STAND_BASE << 16]);
    assert!(high.abstraction);
    assert_eq!(high.stand, Some(ABSTRACTION_STAND_BASE));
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

#[test]
fn one_supplied_quad_zeroes_the_other() {
    let mut context = EntryContext {
        rotation: [9.0; 4],
        ..EntryContext::default()
    };
    let decoded = command_1c(4, &[7.0f32.to_bits(), 8.0f32.to_bits(), 9.0f32.to_bits()]);
    assert_eq!(decoded.words, 3, "no arm-1/2 word precedes it");
    context.set_saved(decoded.position, decoded.rotation);
    assert_eq!(context.position, [7.0, 8.0, 9.0, 1.0]);
    assert_eq!(
        context.rotation, [0.0; 4],
        "sq zero, 0x820(v0) at 0x002E8490"
    );
    assert!(context.written);
}
