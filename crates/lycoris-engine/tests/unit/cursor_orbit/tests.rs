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
    for y in [2, 5, 8, 13, 21, 28] {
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
    cursor.run(Some((2, [4.5, 28.0])), 1.0);
    assert_eq!(
        cursor.draw_position(),
        Some([4, 28]),
        "settled cursor follows animated target with cvt.w.s rounding"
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
fn camp_owner_waits_for_stop_rounds_and_retains_history_across_hidden_runs() {
    let mut camp = CampOrbit::default();
    camp.run(Some([1.5, 2.5]), false);
    assert!(camp.orbit.is_empty());
    camp.run(Some([1.5, 2.5]), true);
    assert!(camp.orbit.is_empty());
    camp.run(Some([1.5, 2.5]), true);
    assert_eq!(camp.orbit.segments().next().unwrap().from, [2, 2]);
    camp.run(Some([10.0, 20.0]), true);
    let checkpoint = camp;
    camp.run(None, false);
    assert_eq!(camp.orbit.segments().next().unwrap().from_alpha, 34);
    camp = checkpoint;
    camp.run(Some([12.0, 20.0]), true);
    assert_eq!(camp.orbit.segments().count(), 3);
    assert_eq!(camp.orbit.segments().next().unwrap().from, [2, 2]);
}
