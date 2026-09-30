use super::*;

#[test]
fn census_counts_everything_and_caps_what_it_keeps() {
    let mut census = Census::default();
    for value in 0..(MAX_DISTINCT as u32 + 10) {
        census.add(value);
    }
    census.add(0u32);
    assert_eq!(census.total, MAX_DISTINCT as u64 + 11);
    assert_eq!(census.seen.len(), MAX_DISTINCT);
    assert!(census.overflowed);
    let mut other = Census::default();
    other.add(0u32);
    census.merge(&other);
    assert_eq!(census.seen.get(&0), Some(&3));
}

#[test]
fn hex_is_lower_case_and_byte_aligned() {
    assert_eq!(hex(&[0x00, 0x0f, 0xb0, 0xff]), "000fb0ff");
    assert_eq!(hex(&[]), "");
}
