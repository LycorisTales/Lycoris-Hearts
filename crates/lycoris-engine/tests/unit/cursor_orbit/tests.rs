use super::*;

#[test]
fn native_scroll_holds_cursor_but_advances_orbit_and_resumes_same_stop() {
    let mut cursor = CampCursor::default();
    cursor.run(Some((7, [100.0, 144.0])), 1.0);
    cursor.run(Some((7, [100.0, 144.0])), 1.0);
    for frame in 0..9 {
        cursor.run_scrolling(Some((8, [100.0, 144.0 - frame as f32 * 4.0])), 1.0, true);
        assert_eq!(cursor.position(), Some([100.0, 144.0]));
        assert!(!cursor.moving());
    }
    assert_eq!(cursor.orbit.orbit.segments().next().unwrap().from_alpha, 20);
    let checkpoint = cursor;
    cursor.run_scrolling(Some((8, [100.0, 144.0])), 1.0, false);
    assert!(!cursor.moving());
    cursor.run(Some((9, [100.0, 112.0])), 1.0);
    assert!(cursor.moving());
    cursor = checkpoint;
    cursor.run_scrolling(None, 1.0, false);
    assert!(!cursor.moving());
}

#[test]
fn nonfinite_cursor_input_and_overflow_refuse_before_any_owner_mutation() {
    let mut cursor = CampCursor::default();
    cursor.run(Some((1, [5.5, -5.5])), 1.0);
    cursor.run(Some((1, [5.5, -5.5])), 1.0);
    let before = cursor;
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        cursor.run(Some((2, [invalid, 10.0])), 1.0);
        assert_eq!(cursor, before);
        cursor.run_scrolling(Some((1, [5.5, -5.5])), invalid, true);
        assert_eq!(cursor, before);
        let mut orbit = before.orbit;
        orbit.run(Some([1.0, invalid]), true);
        assert_eq!(orbit, before.orbit, "invalid samples cannot decay history");
    }

    let mut huge = CampCursor::default();
    huge.run(Some((1, [f32::MAX, 0.0])), 1.0);
    huge.run(Some((2, [-f32::MAX, 0.0])), 1.0);
    let before_overflow = huge;
    huge.run(Some((2, [-f32::MAX, 0.0])), 1.0);
    assert_eq!(
        huge, before_overflow,
        "computed overflow is also transactional"
    );
}
