use super::*;

#[test]
fn sinc_zeros_come_from_the_integers_not_from_sin() {
    assert_eq!(sinc_ratio(0, 160), 1.0);
    assert_eq!(sinc_ratio(320, 160), 0.0);
    assert_eq!(sinc_ratio(-2, 2), 0.0);
    assert!(sinc_ratio(1, 2) > 0.63 && sinc_ratio(1, 2) < 0.64);
}

#[test]
fn bessel_and_window_are_bounded_and_symmetric() {
    assert_eq!(bessel_i0(0.0), 1.0);
    assert!((bessel_i0(1.0) - 1.266_065_877_752_008_4).abs() < 1e-12);
    assert_eq!(kaiser(0.0, KAISER_BETA), 1.0);
    assert_eq!(kaiser(1.0, KAISER_BETA), 0.0);
    assert_eq!(kaiser(-1.5, KAISER_BETA), 0.0);
    assert_eq!(kaiser(0.5, KAISER_BETA), kaiser(-0.5, KAISER_BETA));
}

#[test]
fn integer_upsampling_has_one_exact_pass_through_branch() -> Result<(), RateError> {
    let ratio = RateRatio::try_new(48_000, 96_000)?;
    let (bank, pass_through) = build_bank(ratio)?;
    assert_eq!(pass_through.len(), 2);
    assert_eq!(pass_through[0], TAPS_PER_PHASE / 2);
    assert_eq!(pass_through[1], usize::MAX);
    assert_eq!(bank[TAPS_PER_PHASE / 2], 1.0);
    // Every other tap of the pass-through branch is exactly zero.
    assert!(
        bank[..TAPS_PER_PHASE]
            .iter()
            .enumerate()
            .all(|(tap, value)| tap == TAPS_PER_PHASE / 2 || *value == 0.0)
    );
    Ok(())
}

#[test]
fn every_branch_has_unit_dc_gain() -> Result<(), RateError> {
    let ratio = RateRatio::try_new(48_000, 44_100)?;
    let (bank, _) = build_bank(ratio)?;
    assert_eq!(bank.len(), 147 * TAPS_PER_PHASE);
    for branch in bank.chunks(TAPS_PER_PHASE) {
        let sum: f64 = branch.iter().map(|value| f64::from(*value)).sum();
        assert!((sum - 1.0).abs() < 1e-6, "branch dc gain {sum}");
    }
    Ok(())
}

#[test]
fn unusable_rates_are_refused_with_their_reason() {
    assert_eq!(
        RateConverter::try_new(48_000, 0).err(),
        Some(RateError::ZeroRate)
    );
    assert_eq!(
        RateConverter::try_new(48_000, 4_000).err(),
        Some(RateError::UnsupportedRate(4_000))
    );
    assert_eq!(
        RateConverter::try_new(48_000, 48_001).err(),
        Some(RateError::TooManyPhases {
            rate: 48_001,
            phases: 48_001,
        })
    );
}
