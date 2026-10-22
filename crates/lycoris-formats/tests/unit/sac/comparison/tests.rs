use super::*;
#[test]
fn orders_vu_extended_range_and_clipping_boundaries() -> io::Result<()> {
    let ordered = [
        0xffff_ffff,
        0xff80_0000,
        0xff7f_ffff,
        0xc700_0000,
        0xbf80_0000,
        0x8080_0000,
        0x807f_ffff,
        0x8000_0001,
        0,
        1,
        0x007f_ffff,
        0x0080_0000,
        0x3f80_0000,
        0x46ff_fe00,
        0x7f7f_ffff,
        0x7f80_0000,
        0x7fff_ffff,
    ];
    for (i, &a) in ordered.iter().enumerate() {
        for (j, &b) in ordered.iter().enumerate() {
            assert_eq!(mini(a, b)?, ordered[i.min(j)]);
            assert_eq!(max(a, b)?, ordered[i.max(j)]);
        }
    }
    // All possible signed PCM integers traverse the original clamp bounds.
    for value in i16::MIN..=i16::MAX {
        let input = super::super::conversion::itof0(i32::from(value));
        let bounded = max(mini(input, 0x46ff_fe00)?, 0xc700_0000)?;
        assert_eq!(super::super::conversion::ftoi0(bounded), i32::from(value));
    }
    Ok(())
}
