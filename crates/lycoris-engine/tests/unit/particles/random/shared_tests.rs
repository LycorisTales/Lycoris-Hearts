use super::*;

#[test]
fn zero_bound_does_not_advance_borrowed_native_state_or_accounting() {
    let table = std::array::from_fn(|index| index as u32 * 17);
    let mut shared = EngineRandom::from_state(table, 1).unwrap();
    let mut owner = ParticleRandom::shared(123);
    let mut draws = owner.borrowed(&mut shared);
    assert_eq!(draws.knuth_modulo(0), 0);
    assert_eq!(draws.counts(), DrawCounts::default());
    assert_eq!(draws.knuth_modulo(1), 0); // nonzero bound still draws
    owner.finish_borrow(draws);
    assert_eq!(shared.state(), (table, 2));
    assert_eq!(owner.counts(), DrawCounts { fast: 0, knuth: 1 });
    assert!(owner.parts().1.is_none());
    assert_eq!(shared.next_event_value(), 51);
}
