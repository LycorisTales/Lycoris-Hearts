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
fn warp_names_use_area_priority_visibility_and_rounding() {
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

/// The world display's icons: a kind-4 record fills the first base slot or
/// else the second, kinds 5 and 6 keep their first match, id 0 never matches,
/// and the floor is the current-location record's.
#[test]
fn world_icons_follow_record_order_and_targets() {
    let point = |id, map, kind, floor, x| WarpPoint {
        id,
        map,
        x,
        y: 7,
        radius: 1,
        kind,
        bearing: 0,
        floor,
        arrow: 0,
        cover: 0,
    };
    let region = WarpRegion {
        points: vec![
            point(0, 40, 5, 0, 10),
            point(7, 41, 4, 0, 20),
            point(7, 42, 4, 0, 30),
            point(20, 43, 5, 0, 40),
            point(20, 44, 5, 0, 50),
            point(81, 45, 6, 2, 60),
            point(0, 500, 2, 2, 70),
            point(0, 500, 3, 1, 80),
        ],
        name_rmf: Arc::from(Vec::new()),
    };
    let icon = |setup, anim, x, floor, record| {
        Some(crate::world::game_mode::MapIcon {
            setup,
            anim,
            position: [x, 7],
            floor,
            record,
        })
    };
    let icons = WarpIcons::new(&region, 500, [7, 7, 20, 81]);
    assert_eq!(
        icons.slots,
        [
            icon(694, 698, 20, 0, 1),
            icon(694, 698, 30, 0, 2),
            icon(738, 742, 40, 0, 3),
            icon(746, 750, 60, 2, 5),
        ]
    );
    assert_eq!(icons.floor, 2);
    assert_eq!(WarpIcons::new(&region, 501, [7, 7, 20, 81]).floor, 0);
    assert_eq!(
        WarpIcons::new(&region, 500, [0; 4]).slots,
        [None; 4],
        "id 0 never matches"
    );
}

/// Each icon is its own window, made in point-record order; at their shared
/// depth a later record's icon draws over an earlier one, whatever its slot.
#[test]
fn map_icons_draw_in_record_order() {
    use crate::world::game_mode::MapIcon;
    let point = |id, kind, x| WarpPoint {
        id,
        map: 190,
        x,
        y: 137,
        radius: 1,
        kind,
        bearing: 0,
        floor: 0,
        arrow: 0,
        cover: 0,
    };
    let points = [
        point(111, 6, -33),
        point(111, 5, -33),
        point(392, 4, 18),
        point(7, 4, 50),
    ];
    let icons = MapIcon::select(&points, [392, 7, 111, 111]);
    let order: Vec<(usize, u32)> = MapIcon::draw_order(&icons)
        .into_iter()
        .flatten()
        .map(|(slot, icon)| (slot, icon.record))
        .collect();
    assert_eq!(order, [(3, 0), (2, 1), (0, 2), (1, 3)]);
    let partial = MapIcon::select(&points, [0, 7, 111, 0]);
    let slots: Vec<usize> = MapIcon::draw_order(&partial)
        .into_iter()
        .flatten()
        .map(|(slot, _)| slot)
        .collect();
    assert_eq!(slots, [2, 1], "absent icons are left out");
}

/// The camp free cursor with PAF member 2's object 1
/// (42 x 42, scale 1.0): the clamp's half extent is 21.
#[test]
fn free_cursor_half_extent_comes_from_the_cursor_sprite() {
    assert_eq!(free_cursor_half_extent(0), 21);
    assert_eq!(free_cursor_half_extent(1), 21);
}
