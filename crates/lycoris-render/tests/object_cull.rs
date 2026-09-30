#![allow(clippy::excessive_precision)]
use lycoris_render::{map_scene, object_cull};
use std::io;

fn other(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

const CONSOLE_VIEW: [[f32; 4]; 4] = [
    [0.967075, 0.0, -0.254493, -36.239845],
    [-0.041741, 0.986457, -0.158617, 90.092674],
    [0.251047, 0.164017, 0.953978, 421.46405],
    [0.0, 0.0, 0.0, 1.0],
];

const CONSOLE_GATED_NODES: [(&str, u16, u16, bool); 5] = [
    ("door-flam", 0x0012, 0x0002, true),
    ("kabe03", 0x4012, 0x4002, true),
    ("<node 100>", 0x4002, 0x4002, false),
    ("<node 101>", 0x4002, 0x4002, false),
    ("DOOR03", 0x0012, 0x0002, true),
];

#[test]
fn map163_reproduces_the_consoles_own_facing_verdicts() -> io::Result<()> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let archive =
        lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), 163, limit)?
            .ok_or_else(|| other("map 163 archive absent"))?;
    let scene =
        map_scene::prepare_archive(&archive, limit, &map_scene::MapSceneOptions::default())?;
    let placement = scene
        .placements
        .first()
        .ok_or_else(|| other("map 163 has no slot-3 tree"))?;
    let nodes = &placement.visibility_nodes;
    assert_eq!(
        nodes.len(),
        115,
        "the savestate's live handler holds 115 objects for map 163"
    );

    let gated: Vec<_> = nodes
        .iter()
        .filter(|node| node.object_flags & lycoris_formats::ssf::OBJECT_FACING_GATE != 0)
        .collect();
    assert_eq!(
        gated
            .iter()
            .map(|node| (node.node_index, node.object_flags))
            .collect::<Vec<_>>(),
        vec![
            (10, CONSOLE_GATED_NODES[0].2),
            (11, CONSOLE_GATED_NODES[1].2),
            (100, CONSOLE_GATED_NODES[2].2),
            (101, CONSOLE_GATED_NODES[3].2),
            (107, CONSOLE_GATED_NODES[4].2),
        ],
        "map 163's `object+0x6C` flag words must be the savestate's, less the runtime bit 4"
    );

    assert_eq!(nodes[99].object_flags, 0);
    for (index, expected) in [(10usize, "door-flam"), (107, "DOOR03")] {
        let name = nodes[index].name.as_deref().unwrap_or_default();
        let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
        assert_eq!(
            name,
            expected.as_bytes(),
            "handler index {index} is the savestate's {expected}"
        );
    }

    // 2. The evaluated world matrices are the console's live `+0x90`. `DOOR03`
    //    is the one the shot looks through: `EVA_DOOR03`'s half turn about Y
    //    times its own half turn leaves the identity rotation at
    //    `(-49.03239, -117.18639, -315.76898)`.
    let world = nodes[107]
        .world
        .ok_or_else(|| other("DOOR03 has no evaluated world matrix"))?;
    for (row, expected) in [(0usize, -49.032_39f32), (1, -117.186_39), (2, -315.768_98)] {
        assert!(
            (world[row][3] - expected).abs() < 1e-2,
            "DOOR03 world translation row {row}: {} vs the savestate's {expected}",
            world[row][3]
        );
    }

    // 3. The gate's verdicts, node for node, against the savestate's bit 4.
    let (culled, refused) =
        object_cull::facing_culled_nodes(&CONSOLE_VIEW, nodes, Default::default());
    assert!(refused.is_empty(), "refused coefficients: {refused:?}");
    assert_eq!(
        culled,
        vec![10, 11, 107],
        "the console leaves `+0x6C` bit 4 set on door-flam, kabe03 and DOOR03 and clear on the \
         two nodes parented to the map's culling dummy"
    );
    for (index, (_, _, _, console_culled)) in [10usize, 11, 100, 101, 107]
        .into_iter()
        .zip(CONSOLE_GATED_NODES)
    {
        assert_eq!(
            culled.contains(&(index as u32)),
            console_culled,
            "node {index} disagrees with the savestate's `object+0x6C` bit 4"
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The sphere half: `506_03 - Inside`'s armour stands
// ---------------------------------------------------------------------------

const INSIDE_CAMERA_WORLD: lycoris_assets::skin::MatrixRows = [
    [0.992_341_5, 0.062_654_197, -0.106_454_47, 263.999_94],
    [0.0, 0.861_814_02, 0.507_224_2, -518.0],
    [0.123_523_68, -0.503_339_59, 0.855_214_06, -717.0],
    [0.0, 0.0, 0.0, 1.0],
];
/// The same camera's `+0x290`, `+0x2A0`, `+0x278` and `+0x27C`.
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
            "{name}: this port says {class:?} where the console's object+0x6C is {flags:#06x}"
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

#[test]
fn map504_reproduces_the_consoles_own_sphere_verdicts() -> io::Result<()> {
    let Ok(path) = std::env::var("LYCORIS_GAME_PATH") else {
        println!("LYCORIS_GAME_PATH unset: skipping the map-504 archive half");
        return Ok(());
    };
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let archive =
        lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), 504, limit)?
            .ok_or_else(|| other("map 504 archive absent"))?;
    let scene =
        map_scene::prepare_archive(&archive, limit, &map_scene::MapSceneOptions::default())?;
    let planes = lycoris_assets::camera::FrustumPlanes::from_camera_fields(
        &INSIDE_CAMERA_WORLD,
        INSIDE_VIEWPORT_290,
        INSIDE_VIEWPORT_2A0,
        INSIDE_SCALE_278,
        INSIDE_RATIO_27C,
    )?;
    let mut checked = 0usize;
    let mut with_sphere = 0usize;
    for placement in &scene.placements {
        let (culled, refused) = object_cull::sphere_culled_nodes(
            &planes,
            &placement.visibility_nodes,
            Default::default(),
        );
        assert!(refused.is_empty(), "refused spheres: {refused:?}");
        for node in &placement.visibility_nodes {
            if node.local_sphere.is_some() && node.world.is_some() {
                with_sphere += 1;
            }
            let name = node.name.as_deref().unwrap_or_default();
            let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
            let Ok(name) = std::str::from_utf8(name) else {
                continue;
            };
            let Some((_, centre, radius, flags)) = INSIDE_CONSOLE_SPHERES
                .iter()
                .find(|(console, ..)| *console == name)
            else {
                continue;
            };
            if flags & 0x49 != 0 {
                continue;
            }
            checked += 1;
            let world = node
                .world
                .ok_or_else(|| other("a named map-504 mesh has no evaluated world matrix"))?;
            let local = node
                .local_sphere
                .ok_or_else(|| other("a named map-504 mesh has no FPS bounding sphere"))?;
            let (ours, our_radius) = object_cull::world_sphere(&world, local)
                .ok_or_else(|| other("GetWorldSphere refused a shipped map-504 node"))?;
            for axis in 0..3 {
                assert!(
                    (ours[axis] - centre[axis]).abs() < 1.0,
                    "{name} world sphere centre axis {axis}: {} vs the savestate's {}",
                    ours[axis],
                    centre[axis]
                );
            }
            assert!(
                (our_radius - radius).abs() < 1.0,
                "{name} world sphere radius: {our_radius} vs the savestate's {radius}"
            );
            assert_eq!(
                culled.contains(&node.node_index),
                flags & 0x10 != 0,
                "{name} disagrees with the savestate's object+0x6C bit 4 ({flags:#06x})"
            );
        }
    }
    assert!(
        with_sphere > 100,
        "map 504's meshes must carry FPS bounding spheres; only {with_sphere} did"
    );
    assert_eq!(
        checked, 26,
        "every non-hidden row of INSIDE_CONSOLE_SPHERES must be found in the archive"
    );

    // The same verdicts through the camera object the picture paths build, not
    // just through `from_camera_fields` directly: `GameCamera::frustum_planes`
    // recomputes `+0x278` from `(+0x258 x +0x254) x (+0x2A0[0] - +0x290[0]) / 2
    // / tan(+0x260 / 2)` instead of taking the stored 768.0, and the gate must
    // not depend on which of the two is used.
    let projection = lycoris_assets::camera::CameraProjectionState {
        fog: lycoris_assets::camera::CameraFogCullingFields::from_constructor(),
        ratio_27c: INSIDE_RATIO_27C,
        viewport_290: INSIDE_VIEWPORT_290,
        viewport_2a0: INSIDE_VIEWPORT_2A0,
        scale_254: 1.0,
        scale_258: 0.8,
        angle_260: 0.582_913_58,
        field_274: 0.5,
        flag_3dd: 1,
    };
    let live = projection.frustum_planes(&INSIDE_CAMERA_WORLD)?;
    for placement in &scene.placements {
        let (culled, _) = object_cull::sphere_culled_nodes(
            &live,
            &placement.visibility_nodes,
            Default::default(),
        );
        for node in &placement.visibility_nodes {
            let name = node.name.as_deref().unwrap_or_default();
            let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
            let Ok(name) = std::str::from_utf8(name) else {
                continue;
            };
            let Some((_, _, _, flags)) = INSIDE_CONSOLE_SPHERES
                .iter()
                .find(|(console, ..)| *console == name)
            else {
                continue;
            };
            if flags & 0x49 != 0 {
                continue;
            }
            assert_eq!(
                culled.contains(&node.node_index),
                flags & 0x10 != 0,
                "{name} disagrees with the console through the recomputed +0x278"
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The live-matrix half: map 500's portcullis in `501_01 - Gate.p2s`
// ---------------------------------------------------------------------------

const GATE_CAMERA_WORLD: lycoris_assets::skin::MatrixRows = [
    [
        0.5082535743713379,
        0.6130895018577576,
        0.6048135757446289,
        2392.0,
    ],
    [0.0, 0.7022855281829834, -0.7118952870368958, -74.0],
    [
        -0.8612074851989746,
        0.36182332038879395,
        0.3569391369819641,
        -252.0,
    ],
    [0.0, 0.0, 0.0, 1.0],
];
/// The same camera's `+0x2C0`, the world-to-view matrix the facing gate reads.
const GATE_CAMERA_VIEW: lycoris_assets::skin::MatrixRows = [
    [
        0.5082535743713379,
        0.0,
        -0.8612074851989746,
        -1432.7666015625,
    ],
    [
        0.6130895018577576,
        0.7022855281829834,
        0.36182332038879395,
        -1323.3612060546875,
    ],
    [
        0.6048135757446289,
        -0.7118952870368958,
        0.3569391369819641,
        -1409.4454345703125,
    ],
    [0.0, 0.0, 0.0, 1.0],
];
/// The same camera's `+0x290`, `+0x2A0`, `+0x278` and `+0x27C`.
const GATE_VIEWPORT_290: [f32; 4] = [1760.0, 1840.0, 43.96357727050781, 1.0];
const GATE_VIEWPORT_2A0: [f32; 4] = [2336.0, 2256.0, 16770000.0, 1.0];
const GATE_SCALE_278: f32 = 703.417236328125;
const GATE_RATIO_27C: f32 = 1.375661015510559;

const GATE_MAP_COUNTER: f32 = 258.0;

const GATE_OBJECT: u32 = 0x008B_F590;
const GATE_NODE: u32 = 68;

const POLYGON_KIND: u16 = 0x0100;

fn ee_word(memory: &[u8], address: u32) -> io::Result<u32> {
    let at = (address & 0x01FF_FFFF) as usize;
    let bytes = memory
        .get(at..at + 4)
        .ok_or_else(|| other("EE address out of range"))?;
    Ok(u32::from_le_bytes(
        bytes.try_into().map_err(io::Error::other)?,
    ))
}

fn ee_half(memory: &[u8], address: u32) -> io::Result<u16> {
    let at = (address & 0x01FF_FFFF) as usize;
    let bytes = memory
        .get(at..at + 2)
        .ok_or_else(|| other("EE address out of range"))?;
    Ok(u16::from_le_bytes(
        bytes.try_into().map_err(io::Error::other)?,
    ))
}

fn ee_name(memory: &[u8], record: u32) -> io::Result<String> {
    let base =
        (record.wrapping_add(u32::from(ee_half(memory, record + 2)?)) & 0x01FF_FFFF) as usize;
    let tail = memory
        .get(base..)
        .ok_or_else(|| other("name out of range"))?;
    let end = tail.iter().position(|byte| *byte == 0).unwrap_or(0);
    Ok(String::from_utf8_lossy(&tail[..end]).into_owned())
}

struct LiveObjectRow {
    /// The handler's own object index, which is the FSS node index.
    index: u32,
    object: u32,

    flags: u16,

    kind: u16,
    name: String,
}

fn gate_state_rows(memory: &[u8]) -> io::Result<Vec<LiveObjectRow>> {
    let background = ee_word(memory, 0x003B_2CE8)?;
    let handler = ee_word(memory, background + 0x0C)?;
    let array = ee_word(memory, handler + 0x18)?;
    let count = ee_word(memory, ee_word(memory, handler + 0x20)? + 0x04)?;
    let mut rows = Vec::new();
    for index in 0..count.min(4096) {
        let entry = array + 16 * index;
        let object = ee_word(memory, entry + 0x08)?;
        if object == 0 {
            continue;
        }
        rows.push(LiveObjectRow {
            index,
            object,
            flags: ee_half(memory, object + 0x6C)?,
            kind: ee_half(memory, object + 0x6E)?,
            name: ee_name(memory, ee_word(memory, entry + 0x0C)?)?,
        });
    }
    Ok(rows)
}

#[test]
fn the_501_portcullis_is_culled_at_its_live_matrix_not_its_authored_one() -> io::Result<()> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let Ok(path) = std::env::var("LYCORIS_GAME_PATH") else {
        println!("LYCORIS_GAME_PATH unset: skipping the map-500 archive half");
        return Ok(());
    };
    let Some(memory) = super::common::reference_memory("map-500-gate")? else {
        return Ok(());
    };
    let rows = gate_state_rows(&memory)?;
    let gate = rows
        .iter()
        .find(|row| row.index == GATE_NODE)
        .ok_or_else(|| other("map 500's live handler has no node 68"))?;
    assert_eq!(gate.name, "EVA_gaimon", "handler node 68 is the portcullis");
    assert_eq!(gate.object, GATE_OBJECT);
    assert_eq!(
        gate.kind, POLYGON_KIND,
        "the portcullis is a polygon object, the class GetWorldSphere answers for"
    );
    assert_eq!(
        gate.flags, 0x0000,
        "the console drew the gate: no hide bit and no cull mark"
    );

    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let archive =
        lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), 500, limit)?
            .ok_or_else(|| other("map 500 archive absent"))?;
    let scene =
        map_scene::prepare_archive(&archive, limit, &map_scene::MapSceneOptions::default())?;
    let (chain, animation) = {
        use lycoris_formats::vfs;
        let mut files = vfs::Vfs::new(source.as_ref(), limit);
        // `GetMapFileNumber`: map id + 206.
        (
            files.read(&"706/3~0".parse().map_err(|e| other(&format!("{e}")))?)?,
            files.read(&"706/4~0".parse().map_err(|e| other(&format!("{e}")))?)?,
        )
    };

    let mut object_name = [0; 16];
    object_name[.."EVA_gaimon".len()].copy_from_slice(b"EVA_gaimon");
    let frames = [lycoris_engine::world::map_object_animation::Frame {
        node: GATE_NODE as usize,
        name: object_name,
        frame: 450.0,
        written_this_run: false,
    }];
    let pose = lycoris_render::map_pose::sample_map_pose_with_objects(
        &chain,
        Some(&animation),
        65536,
        Default::default(),
        // 07:00, the daytime band 501/1's saved clock selects.
        7.0 * 1440.0 / 24.0,
        Some(GATE_MAP_COUNTER),
        &frames,
    )?
    .ok_or_else(|| other("map 500 produced no map pose"))?;

    let live_world = pose
        .matrices
        .get(GATE_NODE as usize)
        .and_then(Option::as_ref)
        .ok_or_else(|| other("EVA_gaimon has no posed matrix"))?
        .world;
    for (lane, value) in live_world.iter().flatten().enumerate() {
        let at = GATE_OBJECT + 0x90 + u32::try_from(lane).map_err(io::Error::other)? * 4;
        let console = f32::from_bits(ee_word(&memory, at)?);
        assert!(
            (value - console).abs() < 1e-3,
            "lane {lane}: {value} vs the console's {console}"
        );
    }

    let planes = lycoris_assets::camera::FrustumPlanes::from_camera_fields(
        &GATE_CAMERA_WORLD,
        GATE_VIEWPORT_290,
        GATE_VIEWPORT_2A0,
        GATE_SCALE_278,
        GATE_RATIO_27C,
    )?;
    let placement = scene
        .placements
        .iter()
        .find(|placement| placement.tree_index == pose.tree_index)
        .ok_or_else(|| other("the posed tree has no placement"))?;
    let node = placement
        .visibility_nodes
        .iter()
        .find(|node| node.node_index == GATE_NODE)
        .ok_or_else(|| other("map 500's tree has no node 68"))?;

    let authored = node
        .world
        .ok_or_else(|| other("EVA_gaimon has no authored matrix"))?;
    assert!(
        (authored[1][3] - live_world[1][3]).abs() > 400.0,
        "the authored and live portcullis must be far apart: {} vs {}",
        authored[1][3],
        live_world[1][3]
    );

    let live = object_cull::LiveWorlds::new(&pose.matrices);
    let (authored_culled, _) = object_cull::culled_nodes(
        &GATE_CAMERA_VIEW,
        &planes,
        &placement.visibility_nodes,
        Default::default(),
    );
    let (live_culled, live_refused) = object_cull::culled_nodes(
        &GATE_CAMERA_VIEW,
        &planes,
        &placement.visibility_nodes,
        live,
    );
    assert!(live_refused.is_empty(), "refusals: {live_refused:?}");
    assert!(
        authored_culled.contains(&GATE_NODE),
        "the defect: at the authored matrix this camera rejects the gate"
    );
    assert!(
        !live_culled.contains(&GATE_NODE),
        "at the live matrix the gate is accepted, as the console's +0x6C 0x0000 says"
    );

    // And the whole census, over every node this pass can actually judge: an
    // evaluated matrix and an FPS bounding sphere, and none of the `andi 0x49`
    // skips. The live pass must reproduce the console's own bit 4 for each.
    let mut judged = 0usize;
    let mut authored_wrong = 0usize;
    for node in &placement.visibility_nodes {
        let Some(row) = rows.iter().find(|row| row.index == node.node_index) else {
            continue;
        };

        if row.kind != POLYGON_KIND
            || row.flags & 0x49 != 0
            || node.local_sphere.is_none()
            || node.world.is_none()
        {
            continue;
        }
        judged += 1;
        let console_culled = row.flags & 0x10 != 0;
        assert_eq!(
            live_culled.contains(&node.node_index),
            console_culled,
            "{} (node {}) disagrees with the console's CObject+0x6C {:#06x}",
            row.name,
            node.node_index,
            row.flags
        );
        if authored_culled.contains(&node.node_index) != console_culled {
            authored_wrong += 1;
        }
    }
    println!(
        "map 500: {judged} judged node(s), {authored_wrong} decided wrongly at the authored matrix"
    );
    assert!(
        judged > 60,
        "map 500's meshes must reach the sphere half; only {judged} did"
    );
    assert_eq!(
        authored_wrong, 1,
        "exactly one of map 500's judged nodes is decided differently by the two matrices: the \
         portcullis the script moved"
    );
    Ok(())
}

struct CullCensus {
    judged: usize,
    authored_wrong: Vec<String>,
    live_wrong: Vec<String>,
}

#[expect(clippy::too_many_arguments, reason = "one console state's whole input")]
fn cull_census(
    map: u32,
    state: &str,
    camera_world: &lycoris_assets::skin::MatrixRows,
    camera_view: &lycoris_assets::skin::MatrixRows,
    viewport_290: [f32; 4],
    viewport_2a0: [f32; 4],
    scale_278: f32,
    ratio_27c: f32,
    day_frame: f64,
    map_counter: f32,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
) -> io::Result<Option<CullCensus>> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Ok(path) = std::env::var("LYCORIS_GAME_PATH") else {
        println!("LYCORIS_GAME_PATH unset: skipping map {map}");
        return Ok(None);
    };
    let Some(memory) = super::common::reference_memory(state)? else {
        return Ok(None);
    };
    let rows = gate_state_rows(&memory)?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let archive =
        lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), map, limit)?
            .ok_or_else(|| other("map archive absent"))?;
    let scene =
        map_scene::prepare_archive(&archive, limit, &map_scene::MapSceneOptions::default())?;
    // `GetMapFileNumber`: map id + 206.
    let disk = map + 206;
    let mut files = vfs::Vfs::new(source.as_ref(), limit);
    let chain = files.read(
        &format!("{disk}/3~0")
            .parse()
            .map_err(|e| other(&format!("{e}")))?,
    )?;
    let animation = files.read(
        &format!("{disk}/4~0")
            .parse()
            .map_err(|e| other(&format!("{e}")))?,
    )?;
    let pose = lycoris_render::map_pose::sample_map_pose_with_objects(
        &chain,
        Some(&animation),
        65536,
        Default::default(),
        day_frame,
        Some(map_counter),
        objects,
    )?
    .ok_or_else(|| other("the map produced no pose"))?;
    let placement = scene
        .placements
        .iter()
        .find(|placement| placement.tree_index == pose.tree_index)
        .ok_or_else(|| other("the posed tree has no placement"))?;
    let planes = lycoris_assets::camera::FrustumPlanes::from_camera_fields(
        camera_world,
        viewport_290,
        viewport_2a0,
        scale_278,
        ratio_27c,
    )?;
    let (authored_culled, _) = object_cull::culled_nodes(
        camera_view,
        &planes,
        &placement.visibility_nodes,
        Default::default(),
    );
    let (live_culled, _) = object_cull::culled_nodes(
        camera_view,
        &planes,
        &placement.visibility_nodes,
        object_cull::LiveWorlds::new(&pose.matrices),
    );
    let mut census = CullCensus {
        judged: 0,
        authored_wrong: Vec::new(),
        live_wrong: Vec::new(),
    };
    for node in &placement.visibility_nodes {
        let Some(row) = rows.iter().find(|row| row.index == node.node_index) else {
            continue;
        };
        if row.kind != POLYGON_KIND
            || row.flags & 0x49 != 0
            || node.local_sphere.is_none()
            || node.world.is_none()
        {
            continue;
        }
        census.judged += 1;
        let console = row.flags & 0x10 != 0;
        if authored_culled.contains(&node.node_index) != console {
            census.authored_wrong.push(row.name.clone());
        }
        if live_culled.contains(&node.node_index) != console {
            census.live_wrong.push(row.name.clone());
        }
    }
    Ok(Some(census))
}

/// One console state a fixture map is judged against.
struct CensusCase {
    label: &'static str,
    map: u32,
    state: &'static str,

    world: lycoris_assets::skin::MatrixRows,
    view: lycoris_assets::skin::MatrixRows,

    viewport_290: [f32; 4],
    scale_278: f32,
    ratio_27c: f32,
    day_frame: f64,

    map_counter: f32,
    objects: Vec<lycoris_engine::world::map_object_animation::Frame>,
}

/// The same law over the other console states this workspace holds a map for:
/// 750/1's own gate (map 548), 500/5's door map (163) and 500/13's inn (map 6).
///
/// The rule for a fixture that is not the defect is the standing one: the live
/// pass must be **at least as close** to the console as the authored pass was,
/// and no node may move away from it.
#[test]
fn the_live_matrix_never_moves_a_fixture_away_from_its_console_state() -> io::Result<()> {
    let mut gate_name = [0; 16];
    gate_name[.."EVA_gaimon".len()].copy_from_slice(b"EVA_gaimon");
    let mut door_name = [0; 16];
    door_name[.."EVA_DOOR02".len()].copy_from_slice(b"EVA_DOOR02");
    let cases = [
        CensusCase {
            label: "750/1 gate",
            map: 548,
            state: "map-754-gate",
            world: [
                [
                    0.45080533623695374,
                    -0.20398668944835663,
                    0.8690016865730286,
                    -142.0,
                ],
                [0.0, 0.973537802696228, 0.22852523624897003, -785.0],
                [
                    -0.892622172832489,
                    -0.10302039235830307,
                    0.4388761520385742,
                    -826.0,
                ],
                [0.0, 0.0, 0.0, 1.0],
            ],
            view: [
                [
                    0.45080533623695374,
                    0.0,
                    -0.892622172832489,
                    -673.29150390625,
                ],
                [
                    -0.20398668944835663,
                    0.973537802696228,
                    -0.10302039235830307,
                    650.1661987304688,
                ],
                [
                    0.8690016865730286,
                    0.22852523624897003,
                    0.4388761520385742,
                    665.3021850585938,
                ],
                [0.0, 0.0, 0.0, 1.0],
            ],
            viewport_290: [1760.0, 1840.0, 48.0, 1.0],
            scale_278: 768.0,
            ratio_27c: 1.0317459106445312,
            day_frame: 19.0 * 1440.0 / 24.0,
            map_counter: 212.0,
            objects: vec![lycoris_engine::world::map_object_animation::Frame {
                node: 55,
                name: gate_name,
                frame: 450.0,
                written_this_run: false,
            }],
        },
        // Map 163 at counter 968, with no active object animation.
        CensusCase {
            label: "500/5 door map",
            map: 163,
            state: "map-163-door",
            world: [
                [
                    0.9670745730400085,
                    -0.04174128919839859,
                    0.2510468065738678,
                    -67.0,
                ],
                [0.0, 0.9864574074745178, 0.16401724517345428, -158.0],
                [
                    -0.2544932961463928,
                    -0.15861690044403076,
                    0.9539778828620911,
                    -397.0,
                ],
                [0.0, 0.0, 0.0, 1.0],
            ],
            view: [
                [
                    0.9670745730400085,
                    0.0,
                    -0.2544932961463928,
                    -36.239845275878906,
                ],
                [
                    -0.04174128919839859,
                    0.9864574074745178,
                    -0.15861690044403076,
                    90.0926742553711,
                ],
                [
                    0.2510468065738678,
                    0.16401724517345428,
                    0.9539778828620911,
                    421.46405029296875,
                ],
                [0.0, 0.0, 0.0, 1.0],
            ],
            viewport_290: [1760.0, 1840.0, 48.0, 1.0],
            scale_278: 768.0,
            ratio_27c: 1.0317459106445312,
            day_frame: 0.0,
            map_counter: 967.0,
            objects: Vec::new(),
        },
        // 500/13's `Char.p2s`: map 6, counter 2032, the inn door held at its
        // END frame 60 on handler node 86.
        CensusCase {
            label: "500/13 inn",
            map: 6,
            state: "map-006-event-late",
            world: [
                [
                    0.8064449429512024,
                    -0.04377136379480362,
                    0.5896868109703064,
                    -452.0,
                ],
                [0.0, 0.9972562789916992, 0.0740245133638382, -149.0],
                [
                    -0.5913090705871582,
                    -0.05969669297337532,
                    0.8042324781417847,
                    149.0,
                ],
                [0.0, 0.0, 0.0, 1.0],
            ],
            view: [
                [
                    0.8064449429512024,
                    0.0,
                    -0.5913090705871582,
                    452.6181335449219,
                ],
                [
                    -0.04377136379480362,
                    0.9972562789916992,
                    -0.05969669297337532,
                    137.70130920410156,
                ],
                [
                    0.5896868109703064,
                    0.0740245133638382,
                    0.8042324781417847,
                    157.73741149902344,
                ],
                [0.0, 0.0, 0.0, 1.0],
            ],
            viewport_290: [1760.0, 1840.0, 57.59976577758789, 1.0],
            scale_278: 921.5962524414062,
            ratio_27c: 1.0317459106445312,
            day_frame: 34.29516,
            map_counter: 2031.0,
            objects: vec![lycoris_engine::world::map_object_animation::Frame {
                node: 86,
                name: door_name,
                frame: 60.0,
                written_this_run: false,
            }],
        },
    ];
    for case in &cases {
        let Some(census) = cull_census(
            case.map,
            case.state,
            &case.world,
            &case.view,
            case.viewport_290,
            [2336.0, 2256.0, 16770000.0, 1.0],
            case.scale_278,
            case.ratio_27c,
            case.day_frame,
            case.map_counter,
            &case.objects,
        )?
        else {
            continue;
        };
        println!(
            "{} (map {}): {} judged, authored wrong {:?}, live wrong {:?}",
            case.label, case.map, census.judged, census.authored_wrong, census.live_wrong
        );
        for name in &census.live_wrong {
            assert!(
                census.authored_wrong.contains(name),
                "{}: {name} moved away from the console when the live matrix was used",
                case.label
            );
        }
        assert!(
            census.live_wrong.len() <= census.authored_wrong.len(),
            "{}: the live pass must not be further from the console than the authored one",
            case.label
        );
    }
    Ok(())
}

const CONSOLE_WALL_FADE: [([[f32; 4]; 4], f32); 3] = [
    (
        [
            [0.99931, 0.0, 0.037151, 330.856018],
            [0.007621, 0.978732, -0.205, 93.327057],
            [-0.036361, 0.205141, 0.978057, 1397.825073],
            [0.0, 0.0, 0.0, 1.0],
        ],
        0.2210845,
    ),
    // `401_01 - Wall Fade in 2.p2s`.
    (
        [
            [0.999703, 0.0, 0.024381, 262.337921],
            [0.004928, 0.979357, -0.20208, 90.094208],
            [-0.023878, 0.20214, 0.979066, 1433.955322],
            [0.0, 0.0, 0.0, 1.0],
        ],
        0.4220968,
    ),
    // `401_01 - Wall Fade in 3.p2s`.
    (
        [
            [0.999913, 0.0, -0.013184, 78.200317],
            [-0.002716, 0.978548, -0.206001, 84.057281],
            [0.012902, 0.206019, 0.978463, 1435.981445],
            [0.0, 0.0, 0.0, 1.0],
        ],
        0.9356855,
    ),
];

const CONSOLE_WALL_WORLD: [[f32; 4]; 4] = [
    [5.960_464_5e-8, 0.0, 0.999_999_94, -333.622_44],
    [0.0, 1.0, 0.0, -248.301_93],
    [-0.999_999_94, 0.0, 5.960_464_5e-8, -409.696_44],
    [0.0, 0.0, 0.0, 1.0],
];

#[test]
fn map504_reproduces_the_consoles_own_wall_fade() -> io::Result<()> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let archive =
        lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), 504, limit)?
            .ok_or_else(|| other("map 504 archive absent"))?;
    let scene =
        map_scene::prepare_archive(&archive, limit, &map_scene::MapSceneOptions::default())?;
    let placement = scene
        .placements
        .first()
        .ok_or_else(|| other("map 504 has no slot-3 tree"))?;
    let nodes = &placement.visibility_nodes;
    assert_eq!(
        nodes.len(),
        184,
        "the savestate's live handler holds 184 objects for map 504"
    );

    let faded: Vec<_> = nodes
        .iter()
        .filter(|node| node.object_flags & lycoris_formats::ssf::OBJECT_FACING_FADE != 0)
        .map(|node| (node.node_index, node.object_flags, node.parent))
        .collect();
    assert_eq!(
        faded,
        vec![(38, 0x0802, Some(0)), (39, 0x4802, Some(38))],
        "map 504's authored `object+0x6C` words must be the savestate's"
    );
    let name = nodes[39].name.as_deref().unwrap_or_default();
    let name = &name[..name
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(name.len())];
    assert_eq!(name, b"pic02", "handler 39 is the savestate's pic02");

    let world = nodes[38]
        .world
        .ok_or_else(|| other("the wall has no evaluated world matrix"))?;
    for row in 0..3 {
        for column in 0..4 {
            assert!(
                (world[row][column] - CONSOLE_WALL_WORLD[row][column]).abs() < 1e-3,
                "wall world [{row}][{column}]: {} vs the savestate's {}",
                world[row][column],
                CONSOLE_WALL_WORLD[row][column]
            );
        }
    }

    for (view, expected) in CONSOLE_WALL_FADE {
        let (culled, refused) = object_cull::facing_culled_nodes(&view, nodes, Default::default());
        assert!(refused.is_empty(), "refused coefficients: {refused:?}");
        assert!(
            !culled.contains(&38) && !culled.contains(&39),
            "the wall is accepted at every savestate's camera, not rejected: {culled:?}"
        );
        let (faded, refused) = object_cull::facing_faded_nodes(&view, nodes, Default::default());
        assert!(refused.is_empty(), "refused fades: {refused:?}");
        assert_eq!(
            faded.iter().map(|(node, _)| *node).collect::<Vec<_>>(),
            vec![38, 39],
            "only the two authored bit-11 objects are faded"
        );
        for (node, alpha) in &faded {
            assert!(
                (alpha - expected).abs() < 5e-6,
                "node {node} alpha {alpha} vs the console's `renderer object+0x58C` {expected}"
            );
        }
    }

    // 4. The band is the manager's own constant and nothing else, and every
    //    gated node without bit 11 is never faded at all.
    assert!((object_cull::FACING_FADE_RANGE - 0.25).abs() < f32::EPSILON);
    for node in nodes.iter().filter(|node| {
        node.object_flags & lycoris_formats::ssf::OBJECT_FACING_GATE != 0
            && node.object_flags & lycoris_formats::ssf::OBJECT_FACING_FADE == 0
    }) {
        let Some(world) = node.world else { continue };
        let object = object_cull::FacingObject {
            flags: node.object_flags,
            world,
            parent_world: None,
        };
        assert_eq!(
            object_cull::facing_fade(&CONSOLE_WALL_FADE[0].0, &object)?,
            None,
            "node {} has no bit 11 and must take no fade",
            node.node_index
        );
    }
    Ok(())
}

#[test]
#[ignore = "walks every shipped map archive"]
fn the_shipped_maps_that_author_a_facing_fade() -> io::Result<()> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!("skipped: {} does not exist", path.display());
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let mut maps = 0usize;
    let mut with_fade = Vec::new();
    for map in 0u32..1200 {
        let Some(archive) =
            lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), map, limit)?
        else {
            continue;
        };
        maps += 1;
        let Ok(scene) =
            map_scene::prepare_archive(&archive, limit, &map_scene::MapSceneOptions::default())
        else {
            continue;
        };
        let mut faded = Vec::new();
        for placement in &scene.placements {
            for node in &placement.visibility_nodes {
                let wanted = lycoris_formats::ssf::OBJECT_FACING_GATE
                    | lycoris_formats::ssf::OBJECT_FACING_FADE;
                if node.object_flags & wanted == wanted {
                    faded.push((placement.tree_index, node.node_index, node.object_flags));
                }
            }
        }
        if !faded.is_empty() {
            println!("map {map}: {} fading node(s) {faded:?}", faded.len());
            with_fade.push((map, faded.len()));
        }
    }
    println!(
        "{maps} map archive(s) read, {} of them author a object+0x6C bit 1|11 object: {:?}",
        with_fade.len(),
        with_fade
    );
    // Map 504 is 401/1's own, and it must be in the list whatever else is.
    assert!(
        with_fade
            .iter()
            .any(|(map, count)| *map == 504 && *count == 2),
        "map 504's two fading objects must be found by the corpus walk"
    );
    Ok(())
}
