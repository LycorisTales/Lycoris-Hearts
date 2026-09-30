use super::*;

#[test]
fn retail_list_guard_and_endpoint_wrap() {
    assert_eq!(shoulder_cursor(0, 12, 10, true), None);
    assert_eq!(shoulder_cursor(1, 20, 10, false), None);
    assert_eq!(shoulder_cursor(2, 6, 10, true), Some(5));
    assert_eq!(shoulder_cursor(5, 6, 10, true), Some(0));
    assert_eq!(shoulder_cursor(2, 6, 10, false), Some(0));
    assert_eq!(shoulder_cursor(0, 6, 10, false), Some(5));
    assert_eq!(shoulder_cursor(0, 0, 10, false), None);
}
