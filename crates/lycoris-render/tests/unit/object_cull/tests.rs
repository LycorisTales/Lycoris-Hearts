use super::*;

const CONSOLE_VIEW: MatrixRows = [
    [0.967075, 0.0, -0.254493, -36.239845],
    [-0.041741, 0.986457, -0.158617, 90.092674],
    [0.251047, 0.164017, 0.953978, 421.46405],
    [0.0, 0.0, 0.0, 1.0],
];

fn world(rotation: [[f32; 3]; 3], translation: [f32; 3]) -> MatrixRows {
    [
        [
            rotation[0][0],
            rotation[0][1],
            rotation[0][2],
            translation[0],
        ],
        [
            rotation[1][0],
            rotation[1][1],
            rotation[1][2],
            translation[1],
        ],
        [
            rotation[2][0],
            rotation[2][1],
            rotation[2][2],
            translation[2],
        ],
        [0., 0., 0., 1.],
    ]
}

const IDENTITY_ROTATION: [[f32; 3]; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

#[test]
fn an_ungated_object_is_never_rejected_however_it_faces() -> io::Result<()> {
    let object = FacingObject {
        flags: 0,
        world: world(IDENTITY_ROTATION, [-49.032_39, -117.186_39, -315.768_98]),
        parent_world: None,
    };
    assert!(!facing_rejects(&CONSOLE_VIEW, &object)?);
    Ok(())
}

#[test]
fn map163_door_flam_and_kabe03_share_one_rejection_through_the_parent() -> io::Result<()> {
    let door_flam = world(
        [[1., 0., 0.], [0., 0.990_1, 0.], [0., 0., 1.]],
        [-48.251_97, -5.445_32, -330.159_27],
    );
    let flam = FacingObject {
        flags: lycoris_formats::ssf::OBJECT_FACING_GATE,
        world: door_flam,
        parent_world: None,
    };
    let kabe03 = FacingObject {
        flags: lycoris_formats::ssf::OBJECT_FACING_GATE
            | lycoris_formats::ssf::OBJECT_FACING_USES_PARENT,
        world: world(
            [
                [-0.0, -0.999_85, 0.017_45],
                [1., -0.0, 0.0],
                [0.0, 0.017_45, 0.999_85],
            ],
            [29.105_62, -221.250_38, -283.348_54],
        ),
        parent_world: Some(door_flam),
    };
    assert_eq!(kabe03.tested_world(), &door_flam);
    assert!(facing_rejects(&CONSOLE_VIEW, &flam)?);
    assert!(facing_rejects(&CONSOLE_VIEW, &kabe03)?);
    Ok(())
}

/// Earth Valley map 20 Group01: the PRGL record holds levels `[0.5, 1.0)`
/// and `[0.0, 0.5)`. The LOD run measures the group's position, which the
/// tree moved by its first member LOD01's authored position (88.95, -1022.63,
/// 541.25): (455.78, 1237.34, -11441.96), not the authored (366.83, 2259.97,
/// -11983.21). The saved camera puts that point at view depth 628 (ratio
/// 1.02, no range matches), so level 0, the near cliff the game draws.
#[test]
fn lod_selection_measures_the_absorbed_group_position() {
    let view: MatrixRows = [
        [-0.410_007_9, 0.0, 0.912_081_84, 8779.253],
        [0.285_839_6, 0.949_623_47, 0.128_493_4, 317.63],
        [-0.866_134_5, 0.313_392_5, -0.389_353_2, -3820.0837],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let levels = [(0.5, 1.0), (0.0, 0.5)];
    let point = [455.782_23, 1237.342_5, -11441.955];
    // Move the point `k` view units deeper along the view row (unit length).
    let deeper = |k: f32| {
        [
            point[0] - 0.866_134_5 * k,
            point[1] + 0.313_392_5 * k,
            point[2] - 0.389_353_2 * k,
        ]
    };
    assert_eq!(lod_level(&view, point, &levels), 0);
    // Depth 1000: ratio 0.64 matches the near level.
    assert_eq!(lod_level(&view, deeper(372.0), &levels), 0);
    // Farther than 1280 view units the ratio falls below 0.5: the far level.
    assert_eq!(lod_level(&view, deeper(1000.0), &levels), 1);
    // Behind the eye the ratio is 8.0; nothing matches, so level 0.
    assert_eq!(lod_level(&view, deeper(-1000.0), &levels), 0);
    // A camera 100 units farther back: the absorbed point (depth 728) keeps
    // the near level, where the authored position (depth 1336) would already
    // have switched to the far one.
    let mut back = view;
    back[2][3] += 100.0;
    assert_eq!(lod_level(&back, point, &levels), 0);
    assert_eq!(
        lod_level(&back, [366.832_4, 2259.971_2, -11983.207], &levels),
        1
    );
}

#[test]
fn unselected_lod_members_hide_and_no_camera_hides_every_level() {
    let groups = [crate::map_scene::LodGroup {
        node_index: 1,
        point: [0.0, 0.0, 1000.0],
        levels: vec![
            crate::map_scene::LodLevel {
                min: 0.5,
                max: 1.0,
                nodes: vec![2, 4],
            },
            crate::map_scene::LodLevel {
                min: 0.0,
                max: 0.5,
                nodes: vec![3],
            },
        ],
        never_shown: vec![5],
    }];
    let identity: MatrixRows = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    // Depth 1000: ratio 0.64 selects level 0, so level 1's member hides, and
    // a member past the 64 slots never shows.
    assert_eq!(lod_hidden_nodes(Some(&identity), &groups), vec![3, 5]);
    assert_eq!(lod_hidden_nodes(None, &groups), vec![2, 4, 3, 5]);
}
