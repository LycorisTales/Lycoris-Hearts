use super::*;

/// A 200 x 200 quad standing upright 1000 in front of an identity camera.
const NEAR_WALL: Matrix = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, -1.0, 0.0],
    [0.0, 1.0, 0.0, 1000.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn camera() -> OcclusionCamera {
    OcclusionCamera::new(
        &IDENTITY,
        [-320.0, -224.0, 10.0, 0.0],
        [320.0, 224.0, 100_000.0, 0.0],
        1.0,
    )
}

fn wall(world: Matrix, one_sided: bool) -> Occluder {
    Occluder {
        half_width: 100.0,
        half_depth: 100.0,
        one_sided,
        world,
    }
}

fn wall_at(depth: f32) -> Matrix {
    let mut world = NEAR_WALL;
    world[2][3] = depth;
    world
}

/// MakeOccluder 1F5BD0 and micro 0x1AB: a quad facing the camera hides a
/// sphere wholly behind it, not one in front, beside it or across its edge.
#[test]
fn a_wall_hides_only_what_is_wholly_behind_it() {
    let camera = camera();
    let (listed, nearest) = make_occluder_list(&[wall(NEAR_WALL, true)], &camera);
    assert_eq!(listed.len(), 1);
    assert_eq!(nearest, 1000.0);
    assert!(hidden(&listed, nearest, &camera, [0.0, 0.0, 2000.0], 10.0));
    assert!(!hidden(&listed, nearest, &camera, [0.0, 0.0, 500.0], 10.0));
    assert!(!hidden(
        &listed,
        nearest,
        &camera,
        [1000.0, 0.0, 2000.0],
        10.0
    ));
    assert!(!hidden(
        &listed,
        nearest,
        &camera,
        [190.0, 0.0, 2000.0],
        50.0
    ));
}

/// 1F5DFC..1F5E28: a quad seen from behind flips its normals and still
/// hides, unless it is one-sided.
#[test]
fn a_quad_seen_from_behind_hides_only_when_two_sided() {
    let camera = camera();
    let reversed = [
        [-1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, -1.0, 0.0],
        [0.0, -1.0, 0.0, 1000.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let (listed, nearest) = make_occluder_list(&[wall(reversed, false)], &camera);
    assert!(hidden(&listed, nearest, &camera, [0.0, 0.0, 2000.0], 10.0));
    let (listed, _) = make_occluder_list(&[wall(reversed, true)], &camera);
    assert!(listed.is_empty());
}

/// OcclusionCulling 1F39BC..1F39D8: every occluder's depth gate reads the
/// first listed occluder's +0x218.
#[test]
fn the_first_listed_occluder_gates_every_test() {
    let camera = camera();
    let far_first = [wall(wall_at(3000.0), false), wall(NEAR_WALL, false)];
    let (listed, nearest) = make_occluder_list(&far_first, &camera);
    assert_eq!(nearest, 1000.0);
    assert!(!hidden(&listed, nearest, &camera, [0.0, 0.0, 2000.0], 10.0));
    let near_first = [wall(NEAR_WALL, false), wall(wall_at(3000.0), false)];
    let (listed, nearest) = make_occluder_list(&near_first, &camera);
    assert!(hidden(&listed, nearest, &camera, [0.0, 0.0, 2000.0], 10.0));
}

/// CreateTree 23DDA8..23DE50: a type-0x1F node's PLCO floats and byte, and
/// its channels under the Root at the background Root position.
#[test]
fn a_tree_occluder_reads_its_segment_under_the_root() {
    let package = package();
    let shift = background_vibration::RootPosition {
        node: 0,
        position: [1.0, 2.0, 3.0],
    };
    let mut occluders = Vec::new();
    tree_occluders(&package, Some(shift), &mut occluders);
    assert_eq!(
        occluders,
        vec![Occluder {
            half_width: 100.0,
            half_depth: 50.0,
            one_sided: true,
            world: [
                [1.0, 0.0, 0.0, 11.0],
                [0.0, 1.0, 0.0, 22.0],
                [0.0, 0.0, 1.0, 33.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }]
    );
}

fn package() -> Vec<u8> {
    let mut payload = Vec::new();
    for word in [2_u32, 1, 2, 3] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    payload.extend(node(b"Root", 0, 0, 3, 0, 0, [0.0; 3], 0.0));
    payload.extend(node(
        b"SpOccPlane01",
        0,
        356,
        0,
        0x1F,
        0x03FF,
        [10.0, 20.0, 30.0],
        1.0,
    ));
    payload.extend_from_slice(&1_u32.to_le_bytes());
    let mut package = segment(b"FSS\0", &payload, 0, 16 + payload.len() as u32);
    assert_eq!(package.len(), 356);
    let mut plane = Vec::new();
    plane.extend_from_slice(&100.0_f32.to_le_bytes());
    plane.extend_from_slice(&50.0_f32.to_le_bytes());
    plane.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
    package.extend(segment(b"PLCO", &plane, payload.len() as u32, 0));
    package
}

fn segment(magic: &[u8; 4], payload: &[u8], previous: u32, next: u32) -> Vec<u8> {
    let mut bytes = magic.to_vec();
    for word in [payload.len() as u32, previous, next] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(payload);
    bytes
}

#[allow(clippy::too_many_arguments, reason = "one FSS record's fields")]
fn node(
    name: &[u8],
    parent: i32,
    segment: u32,
    category: u8,
    kind: u8,
    flags: u16,
    position: [f32; 3],
    scale: f32,
) -> Vec<u8> {
    let mut record = vec![0_u8; 0xA0];
    record[0..2].copy_from_slice(&0xA0_u16.to_le_bytes());
    record[2..4].copy_from_slice(&0x90_u16.to_le_bytes());
    record[4..8].copy_from_slice(&parent.to_le_bytes());
    record[8..12].copy_from_slice(&segment.to_le_bytes());
    record[0x0E] = category;
    record[0x0F] = kind;
    record[0x14..0x16].copy_from_slice(&flags.to_le_bytes());
    put(&mut record, 0x24, &[0.0, 0.0, 0.0, 1.0]);
    put(&mut record, 0x34, &position);
    put(&mut record, 0x44, &[scale; 3]);
    put(&mut record, 0x54, &[0.0, 0.0, 0.0, 1.0]);
    put(&mut record, 0x74, &[scale; 3]);
    record[0x90..0x90 + name.len()].copy_from_slice(name);
    record
}

fn put(record: &mut [u8], at: usize, values: &[f32]) {
    for (index, value) in values.iter().enumerate() {
        let start = at + 4 * index;
        record[start..start + 4].copy_from_slice(&value.to_le_bytes());
    }
}
