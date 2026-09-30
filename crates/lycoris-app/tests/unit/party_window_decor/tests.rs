use super::rotated_arrow_x;

#[test]
fn arrow_turn_compresses_to_zero_then_expands_with_native_truncation() {
    assert_eq!(rotated_arrow_x(-12, 17, 32, 1.0), Some((-27, 5)));
    assert_eq!(rotated_arrow_x(-12, 17, 32, 0.5), Some((-20, -4)));
    assert_eq!(rotated_arrow_x(-12, 17, 32, 0.25), Some((-16, -8)));
    assert_eq!(rotated_arrow_x(-12, 17, 32, 0.0), None);
    assert_eq!(rotated_arrow_x(-12, 17, 32, -0.25), Some((-16, -8)));
    assert_eq!(rotated_arrow_x(-12, 17, 32, -1.0), Some((-29, 3)));
}
