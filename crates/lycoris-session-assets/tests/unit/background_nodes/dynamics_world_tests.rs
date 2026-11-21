use super::*;
use lycoris_engine::{dynamics::tables::ColliderKind, world::background_vibration::RootPosition};

const SPHERE: u8 = tables::SPHERE_NODE_TYPE;

fn put(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// A Root, a mesh under it and a sphere collider under the mesh, then the
/// sphere's payload segment.
fn scene() -> Vec<u8> {
    // (name, category, type, parent, position, pivot position)
    let layout: [(&str, u8, u8, u32, [f32; 3], [f32; 3]); 3] = [
        ("Root", 3, 0, 0, [0.0; 3], [0.0; 3]),
        ("mesh", 0, 1, 0, [2.0, 3.0, 4.0], [0.0; 3]),
        ("ball", 0, SPHERE, 1, [5.0, 6.0, 7.0], [1.0, 0.0, 0.0]),
    ];
    let fss = 32 + layout.len() * 0xa0 + 4;
    let mut data = vec![0; fss];
    data[..4].copy_from_slice(b"FSS\0");
    put(&mut data, 4, (fss - 16) as u32);
    put(&mut data, 12, fss as u32);
    for (at, value) in [(16, 2), (20, 1), (24, 3), (28, 3)] {
        put(&mut data, at, value);
    }
    for (index, node) in layout.into_iter().enumerate() {
        let (name, category, node_type, parent, position, pivot) = node;
        let at = 32 + index * 0xa0;
        data[at..at + 2].copy_from_slice(&0xa0_u16.to_le_bytes());
        data[at + 2..at + 4].copy_from_slice(&0x90_u16.to_le_bytes());
        put(&mut data, at + 4, parent);
        if node_type == SPHERE {
            put(&mut data, at + 8, fss as u32);
        }
        data[at + 14] = category;
        data[at + 15] = node_type;
        put(&mut data, at + 0x1c, 0x1ff);
        for offset in [0x20, 0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
            put(&mut data, at + offset, 1.0_f32.to_bits());
        }
        for (axis, (position, pivot)) in position.into_iter().zip(pivot).enumerate() {
            put(&mut data, at + 0x34 + axis * 4, position.to_bits());
            put(&mut data, at + 0x64 + axis * 4, pivot.to_bits());
        }
        put(&mut data, at + 0x84, name.bytes().map(u32::from).sum());
        data[at + 0x90..at + 0x90 + name.len()].copy_from_slice(name.as_bytes());
    }
    put(&mut data, fss - 4, 1);
    // The sphere's radius and friction.
    let mut payload = vec![0; 16];
    payload[..4].copy_from_slice(b"NDNC");
    put(&mut payload, 4, 8);
    payload.extend_from_slice(&1.5_f32.to_le_bytes());
    payload.extend_from_slice(&0.25_f32.to_le_bytes());
    data.extend(payload);
    data
}

fn translation(matrix: Matrix) -> [f32; 3] {
    [matrix[0][3], matrix[1][3], matrix[2][3]]
}

#[test]
fn collider_nodes_compose_base_times_pivot_from_their_parent() -> io::Result<()> {
    let source = scene();
    let nodes = Nodes::prepare(&source, None)?.unwrap();
    let world = nodes.dynamics_world()?.unwrap();
    assert!(world.constraints.is_empty());
    let [ball] = world.collisions.as_slice() else {
        panic!("one world collider, got {:?}", world.collisions);
    };
    assert_eq!(ball.spec.node, 2);
    assert_eq!(ball.spec.kind, ColliderKind::Sphere { radius: 1.5 });
    assert_eq!(ball.spec.friction, 0.25);
    assert_eq!(&ball.name[..4], b"ball");

    let identity = [0.0, 0.0, 0.0, 1.0];
    let local = ssf::TransformChannels {
        rotation: identity,
        position: [5.0, 6.0, 7.0],
        scale: [1.0; 3],
    };
    let pivot = ssf::TransformChannels {
        rotation: identity,
        position: [1.0, 0.0, 0.0],
        scale: [1.0; 3],
    };
    let parent = nodes.matrices[1].unwrap().base;
    let mode = ScaleFlagMode::Authored;
    let expected = transform::compose_node(local, pivot, Some(&parent), 0, mode)?;
    let built = nodes.dynamics_world_matrices[0].unwrap();
    let bits = |matrix: Matrix| matrix.map(|row| row.map(f32::to_bits));
    assert_eq!(bits(built), bits(expected.world));
    assert_eq!(translation(built), [8.0, 9.0, 11.0]);

    let mut state = BackgroundPoseState {
        map: Some(241),
        ..Default::default()
    };
    let sampled = nodes.sample_dynamics_world(&mut None, 241, None, 0.0, &[], &mut state)?;
    assert_eq!(sampled, [Some(built)]);

    // The background Root's position moves the collider as it moves the mesh.
    state.position_before_animation = Some(RootPosition {
        node: 0,
        position: [10.0, 20.0, 30.0],
    });
    let shifted = nodes.sample_dynamics_world(&mut None, 241, None, 0.0, &[], &mut state)?;
    assert_eq!(shifted.len(), 1);
    assert_eq!(shifted[0].map(translation), Some([18.0, 29.0, 41.0]));
    let worlds = nodes.sample_worlds(&mut None, 241, None, 0.0, &[], &mut state)?;
    assert_eq!(worlds[1].map(translation), Some([12.0, 23.0, 34.0]));
    assert!(
        worlds[2].is_none(),
        "the tree's own matrices skip colliders"
    );
    Ok(())
}
