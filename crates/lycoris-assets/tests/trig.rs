#[test]
fn fast_sincos_preserves_lane_order_and_quadrants() -> std::io::Result<()> {
    use lycoris_assets::trig::{fast_cos, fast_sincos};
    for angle in [-9., -6., -3., -1., -0., 0., 1., 3., 6., 9.] {
        let [cosine, sine] = fast_sincos(angle)?;
        let bound = (std::f64::consts::PI.powi(11) / 39_916_800.) as f32 + 3e-6;
        assert!((cosine - angle.cos()).abs() < bound);
        assert!((sine - angle.sin()).abs() < bound);
        assert_eq!(cosine.to_bits(), fast_cos(angle)?.to_bits());
    }
    assert_eq!(fast_sincos(-0.)?[1].to_bits(), (-0f32).to_bits());
    for invalid in [f32::NAN, f32::INFINITY, f32::MAX] {
        assert!(fast_sincos(invalid).is_err());
    }
    Ok(())
}

#[test]
fn polynomial_reduction_matches_axes_and_quadrants() -> std::io::Result<()> {
    use lycoris_assets::trig::{precious_sincos, zero_sincos};
    assert_eq!(precious_sincos(0.)?, zero_sincos());
    assert_eq!(precious_sincos(0.)?[0].to_bits(), 0x3f80_0000);
    assert_eq!(
        precious_sincos(1.)?.map(f32::to_bits),
        [0x3f0a_5140, 0x3f57_6aa4]
    );
    assert_eq!(
        precious_sincos(6.)?.map(f32::to_bits),
        [0x3f75_cdb6, 0xbe8f_1014]
    );
    for angle in [-6., -3.141375, -2., -1., -0.1, 0.1, 1., 2., 3.141375, 6.] {
        let [cosine, sine] = precious_sincos(angle)?;
        // The degree-13 sine polynomial omits x^15/15!. Reduction is to
        // (-pi, pi), so this mathematical bound includes that remainder plus
        // 3e-6 for stored coefficient and host-f32 arithmetic errors here.
        // This is a mathematical bound, not a bit-exact reference.
        let bound = (std::f64::consts::PI.powi(15) / 1_307_674_368_000.0) as f32 + 3e-6;
        assert!((cosine - angle.cos()).abs() < bound, "cos {angle}");
        assert!((sine - angle.sin()).abs() < bound, "sin {angle}");
    }
    assert!(precious_sincos(f32::NAN).is_err());
    assert!(precious_sincos(f32::INFINITY).is_err());
    assert!(precious_sincos(f32::MAX).is_err());
    Ok(())
}
