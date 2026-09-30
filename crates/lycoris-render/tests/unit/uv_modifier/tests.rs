use super::*;
#[test]
fn vu0_itof12_add_ftoi12_preserves_the_packed_halfword_contract() -> io::Result<()> {
    // _$Vu0UVShifter0x00356158: ITOF12.xy,ADD.xy,FTOI12.xy;
    // ApplyModifier0x00280DFC PPACH truncates to the low16bits.
    assert_eq!(shifted(0.25, 0.5, false)?, 0.75);
    assert_eq!(shifted(0.0, 0.5 / 4096.0, false)?, 0.0);
    assert_eq!(shifted(7.0, 2.0, false)?, -7.0);
    assert_eq!(shifted(7.0, 2.0, true)?, 9.0);
    assert_eq!(shifted(-1.0, 2.0, false)?, 1.0);
    assert!(shifted(0.0, f32::NAN, false).is_err());
    Ok(())
}
