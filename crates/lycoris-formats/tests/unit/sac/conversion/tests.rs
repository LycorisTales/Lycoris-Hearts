use super::*;
#[test]
fn signed_halfwords_are_exact_in_both_directions() {
    for value in i16::MIN..=i16::MAX {
        let value = i32::from(value);
        assert_eq!(itof0(value), (value as f32).to_bits());
        assert_eq!(ftoi0(itof0(value)), value);
    }
}
#[test]
fn conversion_edges_truncate_and_saturate() {
    for (value, bits) in [
        (16_777_219, 0x4b80_0001),
        (-16_777_219, 0xcb80_0001),
        (i32::MAX, 0x4eff_ffff),
        (i32::MIN, 0xcf00_0000),
    ] {
        assert_eq!(itof0(value), bits);
    }
    for (bits, value) in [
        (0x8000_0000, 0),
        (0x007f_ffff, 0),
        (0x807f_ffff, 0),
        (0x3ff0_0000, 1),
        (0xbff0_0000, -1),
        (0x4eff_ffff, 2_147_483_520),
        (0x4f00_0000, i32::MAX),
        (0xcf00_0000, i32::MIN),
        (0x7fff_ffff, i32::MAX),
        (0xffff_ffff, i32::MIN),
    ] {
        assert_eq!(ftoi0(bits), value);
    }
}
