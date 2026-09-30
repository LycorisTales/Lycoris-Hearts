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
/// 180 degrees about Y, which is what `EVA_DOOR03` and the culling dummy
/// both carry in map 163.
const HALF_TURN_Y: [[f32; 3]; 3] = [[-1., 0., 0.], [0., 1., 0.], [0., 0., -1.]];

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
fn map163_door03_is_rejected_at_the_console_camera() -> io::Result<()> {
    let object = FacingObject {
        flags: lycoris_formats::ssf::OBJECT_FACING_GATE,
        world: world(IDENTITY_ROTATION, [-49.032_39, -117.186_39, -315.768_98]),
        parent_world: Some(world(HALF_TURN_Y, [27.630_85, 0.0, -333.912_72])),
    };
    let coefficient = facing_coefficient(&CONSOLE_VIEW, object.tested_world())?;
    assert!(
        (coefficient - 0.876_6).abs() < 1e-3,
        "coefficient {coefficient}"
    );
    assert!(facing_rejects(&CONSOLE_VIEW, &object)?);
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

#[test]
fn map163_culling_dummy_children_survive_the_same_gate() -> io::Result<()> {
    // Nodes 100 and 101 also carry `0x4002`, and their `+0x208` is node 99,
    // the map's own culling dummy, whose half-turn about Y aims its local
    // `+Z` back at the eye. The console keeps both (`+0x6C` bit 4 clear),
    // which is what makes bit 14 a *reference* selector rather than a
    // second rejection.
    let dummy = world(HALF_TURN_Y, [-8.935_6, 0.0, 137.381_9]);
    let child = FacingObject {
        flags: lycoris_formats::ssf::OBJECT_FACING_GATE
            | lycoris_formats::ssf::OBJECT_FACING_USES_PARENT,
        world: world(IDENTITY_ROTATION, [29.105_62, -221.250_38, -283.348_54]),
        parent_world: Some(dummy),
    };
    let coefficient = facing_coefficient(&CONSOLE_VIEW, child.tested_world())?;
    assert!(coefficient < 0., "coefficient {coefficient}");
    assert!(!facing_rejects(&CONSOLE_VIEW, &child)?);
    Ok(())
}

#[test]
fn a_null_parent_falls_back_to_the_objects_own_matrix() -> io::Result<()> {
    let object = FacingObject {
        flags: lycoris_formats::ssf::OBJECT_FACING_GATE
            | lycoris_formats::ssf::OBJECT_FACING_USES_PARENT,
        world: world(IDENTITY_ROTATION, [-49.032_39, -117.186_39, -315.768_98]),
        parent_world: None,
    };
    assert_eq!(
        object.tested_world(),
        &world(IDENTITY_ROTATION, [-49.032_39, -117.186_39, -315.768_98])
    );
    assert!(facing_rejects(&CONSOLE_VIEW, &object)?);
    Ok(())
}

#[test]
fn the_create_tree_bit_mapping_is_the_one_the_gate_reads() {
    assert_eq!(lycoris_formats::ssf::OBJECT_FACING_GATE, 0x0002);
    assert_eq!(lycoris_formats::ssf::OBJECT_FACING_USES_PARENT, 0x4000);
    assert_eq!(lycoris_formats::ssf::OBJECT_FACING_FADE, 0x0800);
}
