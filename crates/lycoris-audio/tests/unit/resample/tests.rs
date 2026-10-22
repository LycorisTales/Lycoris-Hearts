use super::*;

#[test]
fn sinc_zeros_come_from_the_integers_not_from_sin() {
    assert_eq!(sinc_ratio(0, 160), 1.0);
    assert_eq!(sinc_ratio(320, 160), 0.0);
    assert_eq!(sinc_ratio(-2, 2), 0.0);
    assert!(sinc_ratio(1, 2) > 0.63 && sinc_ratio(1, 2) < 0.64);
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
