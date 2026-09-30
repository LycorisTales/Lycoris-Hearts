use super::*;
#[test]
fn rejects_overflow_and_truncation() {
    assert!(checked_range(usize::MAX, 1, usize::MAX).is_err());
    assert!(Reader::new(&[1, 2, 3]).u32(0).is_err());
    assert!(Reader::new(&[]).bytes(1, 0).is_err());
    assert_eq!(Reader::new(&[1, 2, 3, 4]).u32(0), Ok(0x04030201));
    assert_eq!(Reader::new(&[]).bytes(0, 0), Ok(&[][..]));
}
