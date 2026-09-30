use super::*;
#[test]
fn signed_control_division_and_halfword_wrap() {
    assert_eq!(combine_controls(-1, 127), 0);
    assert_eq!(combine_controls(-129, 1), -1);
    assert_eq!(combine_controls(128, 32767), 32767);
    assert_eq!(combine_controls(-32768, -32768), 0);
    assert_eq!(combine_controls(256, 32767), -2);
}
