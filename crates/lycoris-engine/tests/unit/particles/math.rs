use super::*;

/// The series' own value at x, summed in f64 for the comparison.
fn series(x: f64) -> f64 {
    1.0 + x
        + x * x / 2.0
        + x.powi(3) / 6.0
        + x.powi(4) / 24.0
        + x.powi(5) / 120.0
        + x.powi(6) / 720.0
}

#[test]
fn fast_exp_is_the_six_term_series_not_exp() {
    for x in [0.0f32, -0.5, -1.0, -2.0, -3.0, -4.0, -6.0] {
        let value = f64::from(fast_exp(x));
        assert!(
            (value - series(f64::from(x))).abs() <= 1.0e-5 * series(f64::from(x)).abs().max(1.0),
            "fast_exp({x}) = {value}"
        );
    }
    // Shaping a full unit with falloff 3 gives 0.6375 where exp would give
    // 0.9502, and falloff 4 turns it negative.
    assert!((shaped(1.0, 3.0) - 0.6375).abs() < 1.0e-5);
    assert!(shaped(1.0, 4.0) < 0.0);
    assert_eq!(shaped(0.25, 0.0), 0.25);
}

#[test]
fn fast_tan_divides_the_fast_sincos_lanes() {
    for angle in [0.0f32, 0.1, 0.5, 0.75, 1.0, 1.2] {
        let [cosine, sine] = fast_sincos(angle);
        assert_eq!(fast_tan(angle).to_bits(), (sine / cosine).to_bits());
        assert!((f64::from(fast_tan(angle)) - f64::from(angle).tan()).abs() < 1.0e-4);
    }
}

#[test]
fn birth_polynomial_and_trig_match_executed_register_words() {
    assert_eq!(fast_exp(-0.25).to_bits(), 0x3f47_5f7b);
    assert_eq!(shaped(0.5, 1.0).to_bits(), 0x3e62_8214);
    assert_eq!(
        fast_sincos(0.75).map(f32::to_bits),
        [0x3f3b_4ff6, 0x3f2e_7fe0]
    );
    assert_eq!(
        fast_sincos(-f32::from_bits(0x4096_cbe4)).map(f32::to_bits),
        [0xbbe2_f177, 0x3f80_001d]
    );
}
