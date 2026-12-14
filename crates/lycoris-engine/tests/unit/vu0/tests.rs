use super::*;
use crate::camera_runtime::r5900;

#[test]
fn vu0_length_is_lane_sum_then_truncated_vsqrt() {
    // (x*x + y*y) + z*z, then VSQRT (a truncated root here).
    let v = [1.0, 2.0, 3.0];
    assert_eq!(length2(v), 14.0);
    assert_eq!(
        length(v).to_bits(),
        r5900::sqrt_register_truncated(14.0).to_bits()
    );
    let root = length([1.0, 1.0, 0.0]);
    assert!(f64::from(root) <= 2f64.sqrt());
    assert!(f64::from(f32::from_bits(root.to_bits() + 1)) > 2f64.sqrt());
}

#[test]
fn vu0_division_by_zero_gives_signed_fmax() {
    assert_eq!(div(1.0, 0.0).to_bits(), 0x7fff_ffff);
    assert_eq!(div(-1.0, 0.0).to_bits(), 0xffff_ffff);
    assert_eq!(rsqrt(1.0, 0.0).to_bits(), 0x7fff_ffff);
    assert_eq!(distance([3.0, 0.0, 4.0], [0.0, 0.0, 0.0]), 5.0);
}

#[test]
fn micro_normalize4_is_lane_squares_then_vrsqrt() {
    // Micro 0xCE: ((x2 + y2) + z2) + w2, RSQRT, mulq.
    let v = [1.0, 2.0, 2.0, 4.0];
    let q = rsqrt(1.0, 25.0);
    assert_eq!(micro_normalize4(v), v.map(|lane| mul(lane, q)));
    // VRSQRT of 0 is +Fmax; every zero lane stays zero.
    assert_eq!(micro_normalize4([0.0; 4]), [0.0; 4]);
}

#[test]
fn micro_quaternion_matrix_puts_the_translation_in_the_w_lanes() {
    let rows = micro_quaternion_matrix([0.0, 0.0, 0.0, 1.0], [3.0, 4.0, 5.0]);
    assert_eq!(
        rows,
        [
            [1.0, 0.0, 0.0, 3.0],
            [0.0, 1.0, 0.0, 4.0],
            [0.0, 0.0, 1.0, 5.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    );
}

#[test]
fn micro_column_lengths_and_normalize_columns_work_per_lane() {
    let rows = [
        [3.0, 0.0, 0.0, 7.0],
        [4.0, 2.0, 0.0, 8.0],
        [0.0, 0.0, 9.0, 9.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert_eq!(micro_column_lengths(&rows), [5.0, 2.0, 9.0]);
    let unit = micro_normalize_columns(&rows);
    let q = rsqrt(1.0, 25.0);
    assert_eq!(unit[0], [mul(3.0, q), 0.0, 0.0, 7.0]);
    assert_eq!(unit[1][1], mul(2.0, rsqrt(1.0, 4.0)));
}

#[test]
fn micro_fast_sin3_uses_x_over_pi_as_the_first_horner_factor() {
    // Micro 0x13D/0x143/0x14F stepped by hand: 4.0 has quotient 1 (odd),
    // so the reduced 4 - pi is negated.
    let x = 4.0f32;
    let scaled = mul(x, f32::from_bits(0x3EA2_F983));
    let n = r5900::cvt_w_s(scaled);
    assert_eq!(n, 1);
    let r = msub(add(0.0, x), r5900::cvt_s_w(n), f32::from_bits(0x4049_0FDB));
    let r2 = mul(r, r);
    let mut p = madd(
        mul(scaled, f32::from_bits(0x2F2E_C9D3)),
        1.0,
        f32::from_bits(0xB2D7_2F34),
    );
    for word in [0x3638_EF1Bu32, 0xB950_0D01, 0x3C08_8889, 0xBE2A_AAAB] {
        p = madd(mul(p, r2), 1.0, f32::from_bits(word));
    }
    let expected = mul(madd(mul(p, r2), 1.0, 1.0), mul(r, -1.0));
    let got = micro_fast_sin3([x, 0.0, 0.5]);
    assert_eq!(got[0].to_bits(), expected.to_bits());
    assert!((got[0] - 4.0f32.sin()).abs() < 1e-5);
    assert_eq!(got[1], 0.0);
}

#[test]
fn micro_inverse_is_gauss_jordan_with_clamped_pivots() {
    let diagonal = [
        [2.0, 0.0, 0.0, 0.0],
        [0.0, 4.0, 0.0, 0.0],
        [0.0, 0.0, 8.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let inverse = micro_inverse(diagonal);
    assert_eq!(inverse[0][0], 0.5);
    assert_eq!(inverse[1][1], 0.25);
    assert_eq!(inverse[2][2], 0.125);
    assert_eq!(inverse[3][3], 1.0);
    // A zero pivot takes `maxy` 1e-5 (micro data qword 0): Q = 1 / 1e-5.
    let mut singular = diagonal;
    singular[0][0] = 0.0;
    assert_eq!(
        micro_inverse(singular)[0][0],
        div(1.0, f32::from_bits(0x3727_C5AC))
    );
}

#[test]
fn quaternion_product_takes_the_first_operand_on_the_left() {
    // (0, 0, 1, 0) (x) (1, 0, 0, 0) = (0, 1, 0, 0); the other order (0, -1, 0, 0).
    assert_eq!(
        quaternion_product([0.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0]),
        [0.0, 1.0, 0.0, 0.0]
    );
    assert_eq!(
        quaternion_product([1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]),
        [0.0, -1.0, 0.0, 0.0]
    );
}

#[test]
fn scalar_and_vector_cancellation_have_distinct_boundaries() {
    let tiny = f32::from_bits(0x3280_0000);
    assert_eq!(r5900::add_register(1., -tiny).to_bits(), 0x3f80_0000);
    assert_eq!(sub(1., tiny).to_bits(), 0x3f7f_ffff);
    assert_eq!(madd(1., -tiny, 1.).to_bits(), 0x3f7f_ffff);
    assert_eq!(length([1., 2., 3.]).to_bits(), 0x406f_7750);
    assert_eq!(r5900::cvt_s_u(0xc487_5487).to_bits(), 0x4f44_8754);
    for (k, hit) in [(20, true), (21, false), (22, false)] {
        let cross = crate::movement::chr_collision::is_cross_lines(
            [0., 2f32.powi(-k)],
            [16., 16.],
            [5., 5.],
            [5., 6.],
        );
        assert_eq!(cross.is_some(), hit);
    }
}

#[test]
fn differential_rotation_and_speed_keep_distinct_reciprocal_paths() {
    let q = [0.1, 0.2, 0.3, 0.9];
    let delta = crate::animation_driver::root_rotation_differ(q, [0., 0., 0., 1.]);
    assert_eq!(
        delta.map(f32::to_bits),
        [0xbdd7_9436, 0xbe57_9436, 0xbea1_af29, 0x3f72_86bc]
    );
    assert_eq!(micro_normalize4(q)[3].to_bits(), 0x3f6c_62a9);
    let speed = crate::animation_speed_differ::AnimationSpeedFromDiffer { rate: 1. };
    assert_eq!(
        speed.playing_speed([0.1, 0.2, 0.3], true).map(f32::to_bits),
        Some(0x3ebf_92a6)
    );
}
