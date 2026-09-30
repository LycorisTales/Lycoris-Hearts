use super::EventLeaveManager;
#[test]
fn membership_uses_low_variant_byte_without_live_actor() {
    let mut manager = EventLeaveManager::default();
    assert!(!manager.check_leave(1000, 0));
    manager.add(1000, 257);
    assert!(!manager.check_leave(1000, 1));
    assert!(!manager.check_leave(1000, 257));
    assert!(manager.check_leave(1000, 0));
    assert!(manager.check_leave(1001, 1));
    manager.release(1000, 1);
    assert!(!manager.check_leave(1001, 1));
}
