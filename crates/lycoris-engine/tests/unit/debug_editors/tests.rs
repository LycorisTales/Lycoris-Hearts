use super::*;

#[test]
fn native_hp_edits_keep_a_positive_hp_cap_alive_and_preserve_bonus() {
    let mut b = [0; 0x84];
    put_i32(&mut b, 0, 75);
    put_i32(&mut b, 4, 95);
    put_i32(&mut b, 8, 20);
    put_i32(&mut b, 12, 110);
    change_common(&mut b, 0, -1000);
    assert_eq!(i32_at(&b, 0), 1);
    change_common(&mut b, 0, 1000);
    assert_eq!(i32_at(&b, 0), 110);
    change_common(&mut b, 1, -1000);
    assert_eq!(i32_at(&b, 4), 0);
    assert_eq!(i32_at(&b, 8), 20);
    assert_eq!(i32_at(&b, 0), 20);
    put_i32(&mut b, 8, 0);
    change_common(&mut b, 1, -1);
    assert_eq!(i32_at(&b, 4), 1);
    assert_eq!(i32_at(&b, 0), 1);
    put_i32(&mut b, 12, 0);
    change_common(&mut b, 1, 1000);
    assert_eq!(i32_at(&b, 0), 0);
    assert_eq!(i32_at(&b, 4), 0);
}
