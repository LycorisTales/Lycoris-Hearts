use super::*;
#[test]
fn out_of_range_keeps_only_the_low_nibble() {
    assert_eq!(OutOfRange::from_byte(0x50), OutOfRange::Clamp);
    assert_eq!(OutOfRange::from_byte(0x13), OutOfRange::PingPong);
    assert_eq!(OutOfRange::from_byte(0xf4), OutOfRange::HoldLastSegment);
    assert_eq!(OutOfRange::from_byte(0x05), OutOfRange::Wrap(5));
    assert_eq!(OutOfRange::from_byte(0x05).nibble(), 5);
}
