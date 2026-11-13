#![allow(clippy::excessive_precision)]
use lycoris_render::object_cull;
use std::io;

// ---------------------------------------------------------------------------
// The sphere half: `506_03 - Inside`'s armour stands
// ---------------------------------------------------------------------------

const INSIDE_CAMERA_WORLD: lycoris_assets::skin::MatrixRows = [
    [0.992_341_5, 0.062_654_197, -0.106_454_47, 263.999_94],
    [0.0, 0.861_814_02, 0.507_224_2, -518.0],
    [0.123_523_68, -0.503_339_59, 0.855_214_06, -717.0],
    [0.0, 0.0, 0.0, 1.0],
];
/// The same camera's two viewport rows, projection scale and aspect ratio.
const INSIDE_VIEWPORT_290: [f32; 4] = [1760.0, 1840.0, 48.0, 1.0];
const INSIDE_VIEWPORT_2A0: [f32; 4] = [2336.0, 2256.0, 16_770_000.0, 1.0];
const INSIDE_SCALE_278: f32 = 768.0;
const INSIDE_RATIO_27C: f32 = 1.031_745_9;

const INSIDE_CONSOLE_SPHERES: &[(&str, [f32; 3], f32, u16)] = &[
    ("EVA_ono02", [-1427.327, -129.834, 65.767], 108.800, 0x0010),
    ("EVA_yoroi02", [-1481.473, -88.244, 51.378], 111.344, 0x0010),
    ("EVA_hed02", [-1480.605, -204.099, 50.184], 29.342, 0x0010),
    ("EVA_yoroi03", [-946.190, -88.244, 47.465], 111.344, 0x0010),
    ("EVA_hed03", [-945.322, -204.099, 46.271], 29.342, 0x0010),
    ("EVA_ono03", [-892.044, -129.834, 61.854], 108.800, 0x0010),
    (
        "EVA_yoroi05",
        [-359.970, -88.244, -505.051],
        111.344,
        0x0010,
    ),
    ("EVA_hed05", [-361.061, -204.099, -506.009], 29.342, 0x0010),
    ("EVA_ono05", [-346.347, -129.816, -559.921], 108.800, 0x0010),
    (
        "EVA_yoroi04",
        [-359.953, -88.244, -146.743],
        111.344,
        0x0010,
    ),
    ("EVA_hed04", [-361.061, -204.099, -146.758], 29.342, 0x0010),
    ("EVA_ono04", [-346.347, -129.816, -200.669], 108.800, 0x0010),
    (
        "EVA_yoroi01",
        [-1995.344, -88.244, 543.648],
        111.344,
        0x0010,
    ),
    ("EVA_hed01", [-1995.906, -204.099, 544.758], 29.342, 0x0010),
    ("EVA_ono01", [-2049.226, -129.834, 527.411], 108.800, 0x0010),
    ("EVA_hed07", [560.958, -204.099, -82.125], 29.342, 0x0010),
    ("EVA_ono07", [543.612, -129.834, -28.805], 108.800, 0x0000),
    ("EVA_yoroi07", [559.848, -88.244, -82.688], 111.344, 0x0000),
    ("EVA_yoroi06", [560.685, -88.244, 481.125], 111.344, 0x0000),
    ("EVA_hed06", [561.795, -204.099, 481.687], 29.342, 0x0000),
    ("EVA_ono06", [544.448, -129.834, 535.007], 108.800, 0x0000),
    ("kaidan01", [-800.072, -99.990, 776.027], 285.854, 0x0000),
    ("yuka", [-678.451, -0.100, 163.017], 1667.420, 0x0000),
    ("EVA_shelf01", [106.879, -115.980, 561.056], 179.393, 0x0000),
    ("EVA_table01", [-85.757, -51.835, -310.007], 150.553, 0x0000),
    ("clock01", [-72.295, -208.295, 611.924], 88.614, 0x0000),
    (
        "EVA_kabe01x",
        [-770.536, -248.302, 178.700],
        1494.062,
        0x0040,
    ),
    ("DOORx01", [386.285, -111.780, -416.213], 135.208, 0x0040),
];

#[test]
fn the_sphere_half_reproduces_the_506_3_armour_stand_marks() -> io::Result<()> {
    let planes = lycoris_assets::camera::FrustumPlanes::from_camera_fields(
        &INSIDE_CAMERA_WORLD,
        INSIDE_VIEWPORT_290,
        INSIDE_VIEWPORT_2A0,
        INSIDE_SCALE_278,
        INSIDE_RATIO_27C,
    )?;
    let mut rejected = 0usize;
    for (name, centre, radius, flags) in INSIDE_CONSOLE_SPHERES {
        if flags & 0x49 != 0 {
            continue;
        }
        let class = planes.classify_sphere(*centre, *radius)?;
        let outside = class == lycoris_assets::camera::SphereFrustumClass::Outside;
        assert_eq!(
            outside,
            flags & 0x10 != 0,
            "{name}: this port says {class:?} where the captured object flags are {flags:#06x}"
        );
        rejected += usize::from(outside);
    }
    assert_eq!(
        rejected, 16,
        "sixteen of the twenty-one armour-stand leaves are outside this camera's frustum"
    );
    Ok(())
}

#[test]
fn the_world_sphere_is_the_local_one_through_the_nodes_matrix() {
    let world: lycoris_assets::skin::MatrixRows = [
        [0.0, 0.0, 2.0, 10.0],
        [0.0, 2.0, 0.0, -20.0],
        [-2.0, 0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let Some((centre, radius)) = object_cull::world_sphere(&world, ([1.0, 2.0, 3.0], 5.0)) else {
        panic!("a finite matrix and a finite local sphere must produce a world sphere");
    };
    assert_eq!(centre, [16.0, -16.0, 28.0]);
    assert_eq!(
        radius, 10.0,
        "the local radius times the matrix's own scale"
    );
    // A nonfinite matrix is refused rather than producing a sphere.
    let broken: lycoris_assets::skin::MatrixRows = [
        [f32::NAN, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert!(object_cull::world_sphere(&broken, ([0.0; 3], 1.0)).is_none());
}
