use super::resolve_capture_character;

#[test]
fn capture_target_resolves_current_character_and_preserves_literals() {
    assert_eq!(resolve_capture_character(0x26AC, 1), 1);
    assert_eq!(resolve_capture_character(280, 1), 280);
}
