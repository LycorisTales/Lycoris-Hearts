// Savestate readings quoted digit for digit (f32 words).
#![allow(clippy::excessive_precision)]
use super::*;

#[test]
fn fade_in_savestate_filter_fields_are_reproduced() {
    let optics = FocusOptics::new(614.4, 576.0, 576.0, 0.720_000_98, 485.472_47);
    assert!(
        (optics.focal - 3.733_333_3).abs() < 1e-5,
        "+0x5EC {}",
        optics.focal
    );
    assert!(
        (optics.range - 164.571_43).abs() < 1e-3,
        "+0x5F8 {}",
        optics.range
    );
    assert!(
        (optics.reciprocal - 0.007_749_698).abs() < 1e-7,
        "+0x5F4 {}",
        optics.reciprocal
    );
    assert!(
        (optics.maximum_radius() - 0.672_245_56).abs() < 1e-4,
        "+0x4B4 {}",
        optics.maximum_radius()
    );
}

/// The kernel is `exp(-1.625 i^2 / r^2)` normalised over `1 + 2*sum`.
#[test]
fn gaussian_weights_are_the_normalised_kernel() {
    let weights = gaussian_weights(2.0);
    assert!(weights.len() > 2);
    let total = weights[0] + 2.0 * weights[1..].iter().sum::<f32>();
    assert!((total - 1.0).abs() < 5e-3, "normalised to {total}");
    let ratio = weights[1] / weights[0];
    let expected = (-GAUSSIAN_COEFFICIENT / 4.0).exp();
    assert!((ratio - expected).abs() < 1e-6, "{ratio} vs {expected}");
    assert_eq!(gaussian_weights(0.0).len(), 1);
}

#[test]
fn aperture_rounding_reaches_the_layer_alpha_threshold() {
    let optics = FocusOptics::new(500., 640., 640., 2.8, 400.);
    let radius = optics.blur_radius(493.6);
    assert_eq!(radius.to_bits(), 0x3cbf_fa1f);
    assert_eq!(layer_blur(radius, false).alpha, 2);
}
