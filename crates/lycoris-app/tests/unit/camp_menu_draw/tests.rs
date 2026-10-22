use super::*;

#[test]
fn camp_clock_dial_follows_native_init_and_update() {
    let at = |hour: i32, minute: i32| hour * 216_000 + minute * 3_600;
    let tau = f32::from_bits(0x40C9_0FDB);
    // Object 6 (index 5) hidden by day, object 5 (index 4) otherwise; the
    // window starts one frame after 6:00 and after 18:00.
    assert_eq!(clock_dial(at(15, 0)).0, 5);
    assert_eq!(clock_dial(at(6, 0)).0, 4);
    assert_eq!(clock_dial(at(6, 0) + 1).0, 5);
    assert_eq!(clock_dial(at(18, 0)).0, 5);
    assert_eq!(clock_dial(at(18, 0) + 1).0, 4);
    assert_eq!(clock_dial(at(23, 59)).0, 4);
    // Whole hours only: 15:59 still reads 3.
    assert_eq!(clock_dial(at(0, 0)).1, 0.0);
    assert_eq!(clock_dial(at(12, 30)).1, 0.0);
    let three = tau - f32::from_bits(0x3F06_0A92) * 3.0;
    assert_eq!(clock_dial(at(15, 0)).1, three);
    assert_eq!(clock_dial(at(15, 59)).1, three);
    assert_eq!(clock_dial(at(3, 0) + 5_184_000).1, three);
}
#[test]
fn camp_back_tint_follows_native_time_of_day() {
    let at = |hour: i32, minute: i32| hour * 216_000 + minute * 3_600;
    assert_eq!(back_tint(at(5, 59)), 0x5A38_1000);
    assert_eq!(back_tint(at(6, 0)), 0x5A3C_3A06);
    assert_eq!(back_tint(at(7, 0)), 0);
    assert_eq!(back_tint(at(17, 29)), 0);
    assert_eq!(back_tint(at(17, 30)), 0x5A12_406E);
    assert_eq!(back_tint(at(18, 30)), 0x5A38_1000);
    assert_eq!(back_tint(5_184_000 * 3 + at(12, 0)), 0, "days wrap by divu");
}
