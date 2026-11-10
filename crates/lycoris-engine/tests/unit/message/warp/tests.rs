use super::*;

#[test]
fn free_cursor_integrates_sixteenths_and_clamps_asymmetrically() {
    // 90/16 truncates to 5, -40/16 to -2; no analog position, no motion.
    assert_eq!(
        free_cursor_step([0.0, 0.0], [90, -40], true, 1.0),
        [5.0, -2.0]
    );
    assert_eq!(
        free_cursor_step([0.0, 0.0], [90, -40], false, 1.0),
        [0.0, 0.0]
    );
    assert_eq!(
        free_cursor_step([0.0, 0.0], [15, -15], true, 1.0),
        [0.0, 0.0]
    );
    assert_eq!(
        free_cursor_step([10.0, 10.0], [32, 32], true, 2.0),
        [14.0, 14.0]
    );
    // Lower bounds keep the 42-pixel sprite's half on screen; upper do not.
    assert_eq!(
        free_cursor_step([-500.0, -500.0], [0, 0], true, 1.0),
        [-299.0, -219.0]
    );
    assert_eq!(
        free_cursor_step([500.0, 500.0], [0, 0], true, 1.0),
        [320.0, 240.0]
    );
}

#[test]
fn warp_names_use_area_priority_visibility_and_native_rounding() {
    let mut points = vec![
        WarpNamePoint {
            map: 123,
            position: [100, -147],
            radius: 100,
            kind: 3,
            unvisited: false,
        },
        WarpNamePoint {
            map: 5,
            position: [120, -147],
            radius: 1,
            kind: 2,
            unvisited: false,
        },
        WarpNamePoint {
            map: 124,
            position: [100, -147],
            radius: 100,
            kind: 3,
            unvisited: false,
        },
    ];
    assert_eq!(hovered_name(&points, [119.5, -147.0]), Some(5));
    assert_eq!(hovered_name(&points, [119.49, -147.0]), Some(124));
    points[1].unvisited = true;
    assert_eq!(
        hovered_name(&points, [120.0, -147.0]),
        None,
        "hidden winner does not fall back to the broad area"
    );
}

#[test]
fn selected_ids_are_authored_ids_and_respect_flags_and_limit() {
    let mut member = Vec::from(30u32.to_le_bytes());
    for id in 0..30u16 {
        let mut row = [0u8; 16];
        row[..2].copy_from_slice(&(1000 + id).to_le_bytes());
        row[10..12].copy_from_slice(&1u16.to_le_bytes());
        row[14..16].copy_from_slice(&(id % 25 + 1).to_le_bytes());
        member.extend_from_slice(&row);
    }
    let region = WarpRegion::parse(&member, Arc::default()).unwrap();
    let ids = region.selected_ids(|flag| flag != 1601);
    assert_eq!(ids.len(), 24);
    assert_eq!(&ids[..3], &[1, 3, 4]);
    assert_eq!(result_for_point(ids[1]), 5);
}

/// CCampFreeCursor::Run USA31C38C..31C3E0 with PAF member 2's object 1
/// (42 x 42, scale 1.0): the clamp's half extent is 21.
#[test]
fn free_cursor_half_extent_comes_from_the_cursor_sprite() {
    assert_eq!(free_cursor_half_extent(0), 21);
    assert_eq!(free_cursor_half_extent(1), 21);
}
