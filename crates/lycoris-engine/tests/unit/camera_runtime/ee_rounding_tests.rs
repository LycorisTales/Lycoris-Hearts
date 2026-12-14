//! The EE float helpers against words read from memory dumps: `div.s` and
//! `sqrt.s` round to nearest, `rsqrt.s` truncates its root and its divide,
//! `mul.s` truncates, `add.s`/`sub.s` align the smaller operand with one guard
//! bit and then truncate. The VU0 forms keep truncating.

use super::{CameraLens, r5900};
use crate::fall_control::ee;

/// A word's exact value built from its bits equals 1.mantissa x 2^(e - 127)
/// for every exponent, 255 included, and exponent 0 keeps only the sign.
#[test]
fn pattern_values_are_exact_for_every_exponent() {
    for exponent in 0u32..=255 {
        for mantissa in [0, 1, 0x40_0000, 0x55_5555, 0x7f_ffff] {
            for sign in [0, 0x8000_0000u32] {
                let bits = sign | exponent << 23 | if exponent == 0 { 0 } else { mantissa };
                let magnitude = if exponent == 0 {
                    0.0
                } else {
                    f64::from(mantissa | 0x80_0000) * 2f64.powi(exponent as i32 - 150)
                };
                let expected = if sign == 0 { magnitude } else { -magnitude };
                assert_eq!(
                    r5900::pattern_value(bits).to_bits(),
                    expected.to_bits(),
                    "{bits:#010x}"
                );
            }
        }
    }
}

/// The camera's projector distance: `div.s` rounds to nearest. `4 - Map312`
/// (angle 0x3F30ECA9, zooms 1.0) stores 0x44480001 and `516_01_4-3` (angle
/// 0x3F1539D3, zooms 0.8) 0x4419999A; truncation gives 0x44480000 and
/// 0x44199999. Both have the 576-wide window 1760..2336.
#[test]
fn camera_scale_matches_the_dump_words() {
    for (zoom, angle, word) in [
        (1.0, 0x3f30_eca9, 0x4448_0001),
        (0.8, 0x3f15_39d3, 0x4419_999a),
    ] {
        let mut lens = CameraLens::background_defaults(576, 416);
        assert_eq!(
            (lens.viewport_290[0], lens.viewport_2a0[0]),
            (1760.0, 2336.0)
        );
        lens.scale_258 = zoom;
        lens.scale_254 = zoom;
        lens.angle_260 = f32::from_bits(angle);
        assert_eq!(lens.calc_projector_distance().to_bits(), word);
    }
    // The quotients alone: 288 / tan, tan stepped by the chopped kernel.
    assert_eq!(
        r5900::div_register(288.0, f32::from_bits(0x3eb8_51eb)).to_bits(),
        0x4448_0001
    );
    assert_eq!(
        r5900::div_register_truncated(288.0, f32::from_bits(0x3eb8_51eb)).to_bits(),
        0x4448_0000
    );
}

/// The fog colour animation: `cvt.s.w` of each byte, `div.s` by 255. State
/// 9's key holds the nearest quotients.
#[test]
fn fog_key_matches_the_dump_words() {
    for (byte, word) in [(147, 0x3f13_9394), (188, 0x3f3c_bcbd), (205, 0x3f4d_cdce)] {
        let lane = r5900::cvt_s_w(byte);
        assert_eq!(r5900::div(lane, 255.0).to_bits(), word);
        assert_eq!(ee::div(lane, 255.0).to_bits(), word);
        // A truncating divide lands one step below.
        assert_eq!(ee::vdiv(lane, 255.0).to_bits(), word - 1);
    }
}

/// The pad read: `rsqrt.s(1, 8100)` truncates its divide (0x3C360B60, where
/// nearest is 0x3C360B61), so a full axis is 0x42B3FFFF and its word 89; the
/// radius `sqrt.s` of that axis squared rounds to nearest, 0x42B3FFFF
/// (+0x40), where truncation gives 0x42B3FFFE.
#[test]
fn pad_axis_and_radius_match_the_dump_words() {
    let squared = ee::cvt_s_w(8100);
    let inverse = ee::rsqrt(1.0, squared);
    assert_eq!(inverse.to_bits(), 0x3c36_0b60);
    assert_eq!(ee::div(1.0, ee::sqrt(squared)).to_bits(), 0x3c36_0b61);
    let axis = ee::mul(ee::cvt_s_w(90), ee::mul(inverse, ee::sqrt(squared)));
    assert_eq!(axis.to_bits(), 0x42b3_ffff);
    assert_eq!(ee::cvt_w_s(axis), 89);
    let square = ee::add(ee::mul(0.0, 0.0), ee::mul(axis, axis));
    assert_eq!(ee::sqrt(square).to_bits(), 0x42b3_ffff);
    assert_eq!(ee::vsqrt(square).to_bits(), 0x42b3_fffe);
}

/// The register edges stay: a zero (or denormal) divisor is +/-Fmax by the
/// sign product, a quotient past Fmax clamps, one below 2^-126 flushes, and
/// ties go to the even word.
#[test]
fn division_edges_and_ties() {
    assert_eq!(r5900::div_register(1.0, 0.0).to_bits(), 0x7fff_ffff);
    assert_eq!(r5900::div_register(-1.0, 0.0).to_bits(), 0xffff_ffff);
    assert_eq!(
        r5900::div_register(1.0, f32::from_bits(0x8000_0001)).to_bits(),
        0xffff_ffff
    );
    assert_eq!(
        r5900::div_register(f32::from_bits(0x7fff_ffff), 0.5).to_bits(),
        0x7fff_ffff
    );
    assert_eq!(
        r5900::div_register(f32::from_bits(0x0080_0000), 4.0).to_bits(),
        0
    );
    // 1 / 3 rounds up to 0x3EAAAAAB; truncation keeps 0x3EAAAAAA.
    assert_eq!(r5900::div_register(1.0, 3.0).to_bits(), 0x3eaa_aaab);
    assert_eq!(
        r5900::div_register_truncated(1.0, 3.0).to_bits(),
        0x3eaa_aaaa
    );
    // 2 / 3, -4 / 3 and 1 / 10 take the nearer word, away from zero here.
    assert_eq!(r5900::div_register(2.0, 3.0).to_bits(), 0x3f2a_aaab);
    assert_eq!(r5900::div_register(-4.0, 3.0).to_bits(), 0xbfaa_aaab);
    assert_eq!(r5900::div_register(1.0, 10.0).to_bits(), 0x3dcc_cccd);
    // An exponent-255 word is an ordinary operand.
    assert_eq!(
        r5900::div_register(f32::from_bits(0x7f80_0000), 2.0).to_bits(),
        0x7f00_0000
    );
}

/// `sqrt.s` rounds to nearest, VSQRT and the root inside `rsqrt.s` truncate;
/// a negative operand takes the root of its magnitude.
#[test]
fn roots_round_by_instruction() {
    assert_eq!(ee::sqrt(5.0).to_bits(), 0x400f_1bbd);
    assert_eq!(ee::vsqrt(5.0).to_bits(), 0x400f_1bbc);
    assert_eq!(ee::sqrt(-5.0).to_bits(), 0x400f_1bbd);
    assert_eq!(ee::sqrt(58.0).to_bits(), 0x40f3_b46a);
    assert_eq!(ee::vsqrt(58.0).to_bits(), 0x40f3_b469);
    assert_eq!(ee::sqrt(4.0), 2.0);
    // rsqrt.s(1, 5): 1 / 0x400F1BBC truncated.
    assert_eq!(
        ee::rsqrt(1.0, 5.0).to_bits(),
        r5900::div_register_truncated(1.0, f32::from_bits(0x400f_1bbc)).to_bits()
    );
    assert_eq!(ee::rsqrt(1.0, 0.0).to_bits(), 0x7fff_ffff);
    assert_eq!(ee::vrsqrt(1.0, 5.0), ee::rsqrt(1.0, 5.0));
}

/// `add.s`/`sub.s` keep one guard bit of the smaller operand: 16770000 -
/// 50.000004 (exponent difference 18, so its 17 lowest word bits are
/// cleared) is 16769950, where the exact difference chops to 16769949.
#[test]
fn subtraction_keeps_one_guard_bit() {
    let far = f32::from_bits(0x4b7f_e3d0);
    assert_eq!(far, 16_770_000.0);
    let near = f32::from_bits(0x4248_0001);
    assert_eq!(ee::sub(far, near), 16_769_950.0);
    assert_eq!(r5900::sub(far, near), 16_769_950.0);
    assert_eq!(r5900::add_unaligned(far, -near), 16_769_949.0);
    // 30 + 0.1 (an auto-rate sum in the same dump): 0x41F0CCCC.
    assert_eq!(ee::add(0.1, 30.0).to_bits(), 0x41f0_cccc);
    // Equal exponents and a one-binade difference lose nothing.
    assert_eq!(ee::sub(3.0, 1.5), 1.5);
    assert_eq!(
        ee::add(1.0, f32::from_bits(0x3f00_0001)).to_bits(),
        0x3fc0_0000
    );
    // Past 24 binades the smaller operand is aligned away entirely.
    assert_eq!(ee::add(1.0, -f32::from_bits(0x0d80_0000)), 1.0);
}

/// The screen matrix on stored camera words: `mul.s` far*near, `sub.s`,
/// `mula.s`/`msub.s` (each product rounded first), `sub.s` far - near, and
/// `div.s` for [2][2] and [2][3]. Inputs and words read from the same object
/// in each dump.
#[test]
fn screen_matrix_depth_lanes_match_the_dump_words() {
    let lanes = |depth_3cc: i32, depth_3d0: i32, near: u32, far: u32| {
        let (ox, oy) = (ee::cvt_s_w(depth_3cc), ee::cvt_s_w(depth_3d0));
        let (near, far) = (f32::from_bits(near), f32::from_bits(far));
        let span = ee::sub(far, near);
        let numerator = ee::sub(ee::mul(ox, far), ee::mul(oy, near));
        let offset = ee::mul(ee::mul(far, near), ee::sub(oy, ox));
        [
            ee::div(numerator, span).to_bits(),
            ee::div(offset, span).to_bits(),
        ]
    };
    // `500_02_finish_walk`.
    assert_eq!(
        lanes(0, 15_728_639, 0x4270_0001, 0x4b7f_e3d0),
        [0xc261_18fd, 0x4e61_0033]
    );
    // `507_01_jack`.
    assert_eq!(
        lanes(0, 15_728_639, 0x4240_0000, 0x4b7f_e3d0),
        [0xc234_13f5, 0x4e34_0021]
    );
    // `1944_weapon`.
    assert_eq!(
        lanes(15_732_736, 16_515_071, 0x4286_5a94, 0x4b7f_e3d0),
        [0x4b70_0ffd, 0x4c48_7b4b]
    );
    // `map_1_nuevo_4by3`.
    assert_eq!(
        lanes(0, 15_728_639, 0x422d_d2c9, 0x4b7f_e3d0),
        [0xc223_07aa, 0x4e22_f5b7]
    );
    // `60fps_ethq_halo1` and `light1`.
    assert_eq!(
        lanes(0, 15_728_639, 0x41fa_9900, 0x4b7f_e3d0),
        [0xc1eb_096d, 0x4dea_ef8b]
    );
    assert_eq!(
        lanes(0, 15_728_639, 0x4270_0004, 0x4b7f_e3d0),
        [0xc261_1900, 0x4e61_0036]
    );
    // The 2-D camera in all 256 dumps where it resolves: its depth range
    // words as the background camera setup stores them, near 100, far 1800.
    assert_eq!(
        lanes(16_515_072, 16_744_447, 0x42c8_0000, 0x44e1_0000),
        [0x4b7b_cb4b, 0x4bb9_4b16]
    );
}

#[test]
fn rate_uses_the_previous_time_and_rounds_each_update() -> std::io::Result<()> {
    use crate::camera_runtime::{CameraRate, ControlPoint, Controller};
    let mut a = ControlPoint::new(0., [100.; 3]);
    let mut b = ControlPoint::new(30., [-22.; 3]);
    a.tangent_out = [0.375; 3];
    b.tangent_in = [4.25; 3];
    let ctrl = Controller::new(false, 1, vec![a, b])?;
    assert_eq!(ctrl.value(7.)[0].to_bits(), 0x42a6_1818);
    for (duration, count) in [(10., 102), (600., 6002), (3600., 36029)] {
        let mut cam = CameraRate::new(ctrl.clone(), super::r5900::add(duration, 0.1));
        let mut position = crate::movement::VectorRate::set_param(duration, [0.; 3], [1.; 3], 1.);
        for _ in 0..count {
            assert!(cam.run(0.1));
            assert!(position.run(0.1));
        }
        assert!(!cam.run(0.1));
        assert!(!position.run(0.1));
    }
    Ok(())
}
