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

/// `500_15`'s filter: `+0x5EC = 5.6000004`, `+0x5F0 = 4.639998`,
/// `+0x5F4 = 0.036512911`, `+0x4B4 = 0.74312401`, from `+0x278 = 921.6`,
/// `+0x244 = 158.97041`.
#[test]
fn map_500_15_savestate_filter_fields_are_reproduced() {
    let optics = FocusOptics::new(921.6, 576.0, 576.0, 4.639_998, 158.970_41);
    assert!((optics.focal - 5.600_000_4).abs() < 1e-5);
    assert!((optics.reciprocal - 0.036_512_911).abs() < 1e-7);
    assert!(
        (optics.maximum_radius() - 0.743_124_01).abs() < 1e-4,
        "+0x4B4 {}",
        optics.maximum_radius()
    );
}

/// `500_17`'s filter: `+0x5EC = 3.0771747`, `+0x5F4 = 0.02537551`,
/// `+0x4B4 = 0.56085163`, from `+0x278 = 506.41504`, `+0x250 = 2.289999`,
/// `+0x244 = 124.34268`.
#[test]
fn map_500_17_savestate_filter_fields_are_reproduced() {
    let optics = FocusOptics::new(506.415_04, 576.0, 576.0, 2.289_999, 124.342_68);
    assert!((optics.focal - 3.077_174_7).abs() < 1e-5);
    assert!((optics.reciprocal - 0.025_375_51).abs() < 1e-7);
    assert!((optics.maximum_radius() - 0.560_851_63).abs() < 1e-4);
}

/// The shift ladder against the three savestates that record both terms:
/// `6 - Fade in` `+0x4B0 = 18.983057` with `+0x5FC = 3` gives `+0x6E0 = 3`,
/// `500_17` `61.090702` gives 2, `500_15` `86.959038` gives 1.
#[test]
fn clut_shift_matches_the_savestates() {
    assert_eq!(clut_shift(18.983_057, 3), 3);
    assert_eq!(clut_shift(61.090_702, 3), 2);
    assert_eq!(clut_shift(86.959_038, 3), 1);
    assert_eq!(clut_shift(0.5, 3), 3, "the ladder's 8 is clamped by +0x5FC");
    assert_eq!(clut_shift(200.0, 3), 0);
}

#[test]
fn layer_blur_selects_the_console_s_reduction() {
    let low = layer_blur(0.672_245_56, false);
    assert_eq!(low.scale, 128);
    assert!((low.radius - (0.6 + 0.6 * (0.672_245_56 / 1.2))).abs() < 1e-6);
    assert_eq!(low.alpha, 72);
    assert_eq!(layer_blur(2.0, false).scale, 128);
    assert!((layer_blur(2.0, false).radius - 2.0).abs() < f32::EPSILON);
    assert_eq!(layer_blur(3.0, false).scale, 91);
    assert_eq!(layer_blur(10.0, false).scale, 64);
    assert_eq!(
        layer_blur(10.0, true).scale,
        91,
        "the flag keeps the 91/128 buffer past 3.938"
    );
}

/// The kernel is `exp(-1.625 i^2 / r^2)` normalised over `1 + 2*sum`.
#[test]
fn gaussian_weights_are_the_console_s_kernel() {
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
fn focus_depth_node_names_the_map_focus_controller_slot() {
    let node = focus_depth_node();
    assert_eq!(node.controller_kind, 0x0A);
    assert_eq!(node.background_offset, 0x14D0);
    assert_eq!(node.handler, 0x0028_9F50);
    assert_eq!(FOCUS_DEPTH_PREFIX_INDEX, 5);
}
