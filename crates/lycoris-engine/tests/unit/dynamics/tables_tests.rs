use super::*;

fn put(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// A node record naming the payload segment at `payload`.
fn record(category: u8, node_type: u8, payload: u32) -> Vec<u8> {
    let mut data = vec![0; 0xa0];
    put(&mut data, 8, payload);
    data[14] = category;
    data[15] = node_type;
    data
}

/// A payload segment: the sixteen-byte header, then the words.
fn segment_bytes(words: &[u32]) -> Vec<u8> {
    let mut data = vec![0; 16];
    for word in words {
        data.extend_from_slice(&word.to_le_bytes());
    }
    data
}

fn named(name: &[u8]) -> [u8; 16] {
    let mut out = [0; 16];
    out[..name.len()].copy_from_slice(name);
    out
}

fn manager(collider: u32, constraint: u32) -> ManagerSpec {
    ManagerSpec {
        node: 0,
        blend: 0.0,
        force: [0.; 3],
        joints: vec![JointSpec {
            node: 0,
            constraint: Some(constraint),
            mass: 1.0,
            radius: 1.0,
            motion_rate: 0.0,
            drag: 0.0,
            rest_rate: 0.0,
            fixed: false,
            flags: joint_flags::POINT_CONSTRAINT,
            link_count: 0,
        }],
        links: Vec::new(),
        collisions: vec![ColliderSpec {
            node: collider,
            kind: ColliderKind::Sphere { radius: 1.0 },
            friction: 0.0,
        }],
        constraints: Vec::new(),
        ik_after_collision: false,
        root: None,
    }
}

#[test]
fn world_nodes_take_unclaimed_colliders_and_constraints_of_category_0_and_2() -> io::Result<()> {
    // (category, type, payload words, name)
    let f = f32::to_bits;
    let layout: [(u8, u8, Vec<u32>, &[u8]); 9] = [
        (0, MANAGER_NODE_TYPE, vec![0], b"manager"),
        (0, SPHERE_NODE_TYPE, vec![f(1.0), f(0.5)], b"claimed"),
        (0, BOX_NODE_TYPE, vec![f(1.0); 3], b"own box"),
        (2, SPHERE_NODE_TYPE, vec![f(3.0), f(0.25)], b"ball"),
        (1, CAPSULE_NODE_TYPE, vec![f(1.0); 3], b"category 1"),
        (
            0,
            PLANE_NODE_TYPE,
            vec![MODERN_BOX_MAGIC, f(0.75)],
            b"floor",
        ),
        (3, LIMITED_PLANE_NODE_TYPE, vec![0; 4], b"category 3"),
        (0, 1, vec![0], b"mesh"),
        (
            0,
            CAPSULE_NODE_TYPE,
            vec![f(2.0), f(4.0), f(0.125)],
            b"pole",
        ),
    ];
    let records: Vec<Vec<u8>> = layout
        .iter()
        .enumerate()
        .map(|(index, (category, node_type, _, _))| {
            record(*category, *node_type, 0x1000 + 0x100 * index as u32)
        })
        .collect();
    let names: Vec<[u8; 16]> = layout.iter().map(|(.., name)| named(name)).collect();
    let payloads: Vec<Vec<u8>> = layout
        .iter()
        .map(|(_, _, words, _)| segment_bytes(words))
        .collect();
    let tree = ssf::Tree {
        flags: 1,
        nodes: records
            .iter()
            .zip(&names)
            .enumerate()
            .map(|(index, (data, name))| ssf::Node {
                offset: index * 0xa0,
                data,
                name: Some(name.as_slice()),
            })
            .collect(),
        commands: Vec::new(),
    };
    let segments: Vec<Segment<'_>> = payloads
        .iter()
        .enumerate()
        .map(|(index, data)| Segment {
            magic: *b"NDNC",
            offset: 0x1000 + 0x100 * index,
            previous_size: 0,
            next_delta: 0,
            data,
        })
        .collect();

    let nodes = world_nodes(&tree, &segments, &[manager(1, 2)])?;
    assert_eq!(
        nodes.collisions,
        [
            WorldNode {
                spec: ColliderSpec {
                    node: 3,
                    kind: ColliderKind::Sphere { radius: 3.0 },
                    friction: 0.25,
                },
                name: named(b"ball"),
            },
            WorldNode {
                spec: ColliderSpec {
                    node: 8,
                    kind: ColliderKind::Capsule {
                        radius: 2.0,
                        length: 4.0,
                    },
                    friction: 0.125,
                },
                name: named(b"pole"),
            },
        ]
    );
    assert_eq!(
        nodes.constraints,
        [WorldNode {
            spec: ColliderSpec {
                node: 5,
                kind: ColliderKind::Plane,
                friction: 0.75,
            },
            name: named(b"floor"),
        }]
    );

    // With no manager claiming them, the manager's own collider and box join.
    let unclaimed = world_nodes(&tree, &segments, &[])?;
    let collisions: Vec<u32> = unclaimed.collisions.iter().map(|n| n.spec.node).collect();
    let constraints: Vec<u32> = unclaimed.constraints.iter().map(|n| n.spec.node).collect();
    assert_eq!(collisions, [1, 3, 8]);
    assert_eq!(constraints, [2, 5]);
    assert_eq!(world_list_of(1, SPHERE_NODE_TYPE), None);
    assert_eq!(world_list_of(3, BOX_NODE_TYPE), None);
    assert_eq!(
        world_list_of(2, LIMITED_PLANE_NODE_TYPE),
        Some(WorldList::Constraint)
    );
    Ok(())
}
