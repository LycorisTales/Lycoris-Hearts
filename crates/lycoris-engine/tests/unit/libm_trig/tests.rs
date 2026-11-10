use super::*;

// Expected words come from stepping the USA instructions of sinf 1214D0 /
// cosf 1212F8 (and the kernels, __ieee754_rem_pio2f 11FEA0,
// __kernel_rem_pio2f 120470, floorf 1213F8, scalbnf 108770) on exact
// rationals with the dumps' COP1 model (ee-division-rounding.md): mul.s and
// cvt.s.w truncate, add.s/sub.s align the smaller operand with one guard bit
// and truncate. The routines run no div.s or sqrt.s. (Exact-sum add.s gave
// 0x3EF57743, 0x3DCC7576/0x3F7EB897, 0x3F576AA3/0x3F0A5140, 0x3F68C7B7/
// 0xBED51132, 0xBF7D7025, 0xBF0B44F7, 0xBF01A12D/0x3F5CC0ED, 0x3F53AE60 and
// 0x3F344B08/0x3F35BE1F.)

fn case(x: f32, sine: u32, cosine: u32) {
    assert_eq!(sinf(x).to_bits(), sine, "sinf({x})");
    assert_eq!(cosf(x).to_bits(), cosine, "cosf({x})");
}

#[test]
fn libm_sinf_cosf_kernel_arm_matches_retail_words() {
    // |x| <= pi/4: the kernels directly.
    case(0.5, 0x3EF5_7744, 0x3F60_A940);
    case(0.1, 0x3DCC_7577, 0x3F7E_B898);
    // |x| < 2^-27: x and 1 unchanged.
    case(f32::from_bits(0x3089_705F), 0x3089_705F, 0x3F80_0000);
}

#[test]
fn libm_sinf_cosf_one_step_reduction_matches_retail_words() {
    // |x| < 3pi/4: one subtraction of pi/2 (11FF04..11FFE4).
    case(1.0, 0x3F57_6AA5, 0x3F0A_5141);
    case(2.0, 0x3F68_C7B8, 0xBED5_1133);
    case(-3.0, 0xBE10_81C3, 0xBF7D_7026);
}

#[test]
fn libm_sinf_cosf_medium_reduction_matches_retail_words() {
    // |x| <= 2^7 pi/2 (11FFF8..120174).
    case(10.0, 0xBF0B_44F8, 0xBF56_CD64);
    case(100.0, 0xBF01_A12E, 0x3F5C_C0EE);
}

#[test]
fn libm_sinf_cosf_large_reduction_uses_kernel_rem_pio2f() {
    // Past 0x43490F80 (120178..120234 and __kernel_rem_pio2f 120470).
    case(1000.0, 0x3F53_AE61, 0x3F0F_F813);
    case(f32::from_bits(0xC640_E6B6), 0x3F34_4B09, 0x3F35_BE20);
}

#[test]
fn libm_asinf_keeps_retail_out_of_range_word() {
    // 11ED78..11ED90: |x| > 1 is (x-x)/(x-x), the +Fmax register word.
    assert_eq!(asinf(1.5).to_bits(), ASINF_OUT_OF_RANGE);
    assert_eq!(asinf(-1.0000001).to_bits(), ASINF_OUT_OF_RANGE);
    assert_eq!(held(asinf(1.5)), f32::MAX);
    assert_eq!(held(ee::neg(asinf(1.5))), -f32::MAX);
    // In range it is the same routine as sdk_asin.
    assert_eq!(
        asinf(0.25).to_bits(),
        crate::particles::frame::sdk_asin(0.25).to_bits()
    );
}
