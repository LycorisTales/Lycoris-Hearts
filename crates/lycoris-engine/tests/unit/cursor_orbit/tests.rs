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
fn camp_cursor_keeps_departed_geometry_and_native_remaining_time_retargeting() {
    let mut cursor = CampCursor::default();
    cursor.run(Some((1, [0.0, 0.0])), 1.0);
    cursor.run(Some((2, [0.0, 28.0])), 1.0);
    assert_eq!(cursor.draw_position(), Some([0, 0]));
    for y in [2, 4, 8, 13, 20, 28] {
        cursor.run(Some((2, [0.0, 28.0])), 1.0);
        assert_eq!(cursor.draw_position(), Some([0, y]));
    }
    let checkpoint = cursor;
    cursor.run(None, 1.0);
    // The old stop can be destroyed; its coordinates are still owned.
    cursor.run(Some((3, [120.0, -90.0])), 1.0);
    assert_eq!(cursor.draw_position(), Some([0, 28]));
    assert!(
        cursor
            .orbit
            .orbit
            .segments()
            .any(|segment| segment.to == [0, 28])
    );
    assert!(cursor.moving());
    cursor = checkpoint;
    cursor.run(Some((2, [5.5, -5.5])), 1.0);
    assert_eq!(
        cursor.draw_position(),
        Some([5, -5]),
        "settled cursor truncates the complete float target toward zero"
    );
}

#[test]
fn native_orbit_capacity_and_gradient_survive_continuous_motion_and_rest() {
    let mut orbit = CursorOrbit::default();
    for x in 0..40 {
        orbit.decay();
        orbit.set_point([x, 0]);
    }
    let points: Vec<_> = orbit.segments().copied().collect();
    assert_eq!(points.len(), 19);
    assert_eq!(
        (points[0].from, points[0].from_alpha, points[0].to_alpha),
        ([21, 0], 2, 4)
    );
    assert_eq!((points[17].from_alpha, points[17].to_alpha), (36, 38));
    for _ in 0..19 {
        orbit.decay();
    }
    assert!(orbit.segments().all(|point| point.from_alpha == 0));
    // The reused last slot retains its native endpoint colour even though
    // it is degenerate; this is not an invented periodically renewed trail.
    assert_eq!(orbit.segments().count(), 1);
    orbit.set_point([40, 10]);
    assert_eq!(orbit.segments().next().unwrap().to, [40, 10]);
}

#[test]
fn camp_owner_waits_for_stop_truncates_and_retains_history_across_hidden_runs() {
    let mut camp = CampOrbit::default();
    camp.run(Some([1.5, 2.5]), false);
    assert!(camp.orbit.is_empty());
    camp.run(Some([1.5, 2.5]), true);
    assert!(camp.orbit.is_empty());
    camp.run(Some([1.5, 2.5]), true);
    assert_eq!(camp.orbit.segments().next().unwrap().from, [1, 2]);
    camp.run(Some([10.0, 20.0]), true);
    let checkpoint = camp;
    camp.run(None, false);
    assert_eq!(camp.orbit.segments().next().unwrap().from_alpha, 34);
    camp = checkpoint;
    camp.run(Some([12.0, 20.0]), true);
    assert_eq!(camp.orbit.segments().count(), 3);
    assert_eq!(camp.orbit.segments().next().unwrap().from, [1, 2]);
}

#[test]
fn native_cursor_conversion_truncates_saturates_then_stores_the_low_halfword() {
    for (value, expected) in [
        (0.75, 0),
        (-0.75, 0),
        (-0.25, 0),
        (1.5, 1),
        (-1.5, -1),
        (1.75, 1),
        (-1.75, -1),
        (32768.75, -32768),
        (-32768.75, -32768),
        (2147483648.0, -1),
        (-2147483648.0, 0),
    ] {
        assert_eq!(native_cursor_halfword(value), Some(expected), "{value}");
    }
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(native_cursor_halfword(invalid), None);
        assert_eq!(native_cursor_position([1.0, invalid]), None);
    }
}

#[test]
fn fractional_samples_retain_float_future_and_do_not_add_quantized_orbit_points() {
    let mut orbit = CampOrbit::default();
    orbit.run(Some([0.0, 0.0]), true);
    orbit.run(Some([0.0, 0.0]), true);
    assert_eq!(orbit.orbit.segments().count(), 1);
    orbit.run(Some([0.75, -0.75]), true);
    assert_eq!(orbit.orbit.segments().count(), 1);
    assert_eq!(orbit.orbit.segments().next().unwrap().from, [0, 0]);
    assert_eq!(orbit.orbit.segments().next().unwrap().from_alpha, 36);

    let mut first = CampCursor::default();
    let mut second = CampCursor::default();
    first.run(Some((1, [0.75, -0.75])), 1.0);
    second.run(Some((1, [0.25, -0.25])), 1.0);
    assert_eq!(first.draw_position(), second.draw_position());
    assert_eq!(first.orbit, second.orbit);
    let words = |cursor: &CampCursor| {
        let mut words = Vec::new();
        cursor.fold_digest(&mut |word| words.push(word));
        words
    };
    assert_ne!(
        words(&first),
        words(&second),
        "float future is not quantized"
    );
    first.run(Some((2, [12.75, -10.75])), 1.0);
    first.run(Some((2, [12.75, -10.75])), 1.0);
    assert_ne!(
        first.position().unwrap()[0],
        f32::from(first.draw_position().unwrap()[0])
    );
    let mut restored = first;
    for target in [
        Some((2, [12.75, -10.75])),
        Some((2, [13.5, -11.5])),
        None,
        Some((3, [-7.75, 5.75])),
        Some((3, [-7.75, 5.75])),
        Some((3, [-7.75, 5.75])),
    ] {
        first.run(target, 1.0);
        restored.run(target, 1.0);
        assert_eq!(first, restored);
        assert_eq!(words(&first), words(&restored));
    }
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
