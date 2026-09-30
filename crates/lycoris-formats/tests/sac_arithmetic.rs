use lycoris_formats::sac::{
    arithmetic::Portable,
    output::VuOutputArithmetic,
    pass1::{VuAccumulator, VuArithmetic},
};

#[test]
fn portable_conversions_and_zero_ties() -> std::io::Result<()> {
    let mut p = Portable::default();
    let edge = p.itof0(-32768)?;
    assert_eq!(p.ftoi0(edge)?, -32768);
    assert_eq!(p.mini(0, 0x8000_0000)?, 0x8000_0000);
    assert!(p.add(0x7f80_0000, 0).is_err());
    assert!(
        p.mul(f32::MAX.to_bits(), f32::from_bits(0x4000_0000).to_bits())
            .is_err()
    );
    assert!(p.div(1.0f32.to_bits(), 0).is_err());
    let one = p.itof0(1)?;
    let two = p.itof0(2)?;
    let ten = p.itof0(10)?;
    assert_eq!(p.madd(ten, one, two)?, p.itof0(12)?);
    assert_eq!(p.msub(ten, one, two)?, p.itof0(8)?);
    Ok(())
}
