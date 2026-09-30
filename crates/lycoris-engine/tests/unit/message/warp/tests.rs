use super::*;

#[test]
fn world_map_covers_hide_while_their_flag_is_set() {
    assert_eq!(world_map_covers(|_| false), 0xFFFF);
    assert_eq!(world_map_covers(|_| true), 0);
    // Objects 16 and 17 share index 12 (flag 1512).
    let mask = world_map_covers(|flag| flag == 1512);
    assert_eq!(mask, 0xFFFF & !(1 << 8) & !(1 << 9));
    assert_eq!(world_map_covers(|flag| flag == 1536), 0x7FFF);
}
#[test]
fn native_region_boundaries_and_member_roles() {
    assert_eq!(
        [region(999), region(1000), region(2000), region(3000)],
        [Some(1), Some(0), Some(2), None]
    );
    assert_eq!(
        [point_member(0), point_member(1), point_member(2)],
        [Some(1), Some(3), Some(5)]
    );
    assert_eq!(
        [name_member(0), name_member(1), name_member(2)],
        [Some(2), Some(4), Some(6)]
    );
    assert_eq!(TEXTURE_MEMBERS[1], [53, 54, 55]);
    assert_eq!(point_member(region(999).unwrap()), Some(3));
    assert_eq!(name_member(region(999).unwrap()), Some(4));
    assert_eq!(name_packet(2007), 7);
    assert_eq!(result_for_point(23), 25);
}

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
fn hover_uses_the_record_radius_and_source_order() {
    let points = [(4, 72, -147, 15), (5, 80, -147, 15)];
    assert_eq!(hovered_point(&points, [72.9, -147.9]), Some(4));
    // Exactly 15 away is not inside. Truncation is toward zero, so
    // -132.9 is -132 (still 15 away) while -133.9 is -133 (14 away).
    assert_eq!(hovered_point(&points, [72.0, -132.0]), None);
    assert_eq!(hovered_point(&points, [72.0, -132.9]), None);
    assert_eq!(hovered_point(&points, [72.0, -133.9]), Some(4));
    // Both contain x=86 (14 and 6 away); source order picks ID4.
    assert_eq!(hovered_point(&points, [86.0, -147.0]), Some(4));
    assert_eq!(hovered_point(&points, [88.0, -147.0]), Some(5));
    assert_eq!(hovered_point(&points, [0.0, 0.0]), None);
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
