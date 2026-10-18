use lycoris_assets::transform::{
    NodeMatrices, ScaleFlagMode, composes_hierarchy_matrix, evaluate_tree,
};
use lycoris_formats::ssf::{Node, Tree};

const IDENTITY: [[f32; 4]; 4] = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

/// Borrow a record array as an `FSS` tree, in file order.
fn borrow(bytes: &[Vec<u8>]) -> Tree<'_> {
    Tree {
        flags: 0,
        nodes: bytes
            .iter()
            .enumerate()
            .map(|(offset, data)| Node {
                offset,
                data,
                name: None,
            })
            .collect(),
        commands: vec![],
    }
}

#[test]
fn tree_uses_runtime_root_and_bounds_unresolved_objects() -> std::io::Result<()> {
    let mut bytes = vec![vec![0u8; 0x90]; 4];
    for (index, data) in bytes.iter_mut().enumerate() {
        data[4..8].copy_from_slice(&(if index == 0 { 0 } else { index as i32 - 1 }).to_le_bytes());
        data[14] = if index == 0 { 3 } else { 2 };
        data[15] = if index == 0 { 0 } else { 9 };
        if index != 0 {
            for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
                data[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
            }
            data[0x34..0x38].copy_from_slice(&1f32.to_le_bytes());
        }
    }
    bytes[1][0x64..0x68].copy_from_slice(&100f32.to_le_bytes());
    bytes[3][15] = 0x40; // Modifier has no standard matrix entry.
    fn tree(bytes: &[Vec<u8>]) -> Tree<'_> {
        Tree {
            flags: 0,
            nodes: bytes
                .iter()
                .enumerate()
                .map(|(offset, data)| Node {
                    offset,
                    data,
                    name: None,
                })
                .collect(),
            commands: vec![],
        }
    }
    let root = NodeMatrices {
        base: [
            [1., 0., 0., 10.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ],
        world: [[0.; 4]; 4],
    };
    let matrices = evaluate_tree(&tree(&bytes), root, ScaleFlagMode::ForceInherit, 4)?;
    let first = matrices[1].ok_or_else(|| std::io::Error::other("missing first child"))?;
    let second = matrices[2].ok_or_else(|| std::io::Error::other("missing second child"))?;
    assert_eq!(first.base[0][3], 11.);
    assert_eq!(first.world[0][3], 111.);
    assert_eq!(second.world[0][3], 12.);
    assert!(matrices[3].is_none());
    assert!(evaluate_tree(&tree(&bytes), root, ScaleFlagMode::ForceInherit, 3).is_err());
    bytes[1][15] = 0x40;
    assert!(evaluate_tree(&tree(&bytes), root, ScaleFlagMode::ForceInherit, 4).is_err());
    Ok(())
}

#[test]
fn a_category_one_type_four_parent_poses_its_child() -> std::io::Result<()> {
    // 0: category-3 runtime root. 1: category 1 / type 4, translated by x = 3
    // with a pivot translated by y = 7. 2: category 2 / type 1, its child,
    // translated by x = 5.
    let mut bytes = vec![vec![0u8; 0x90]; 3];
    for (index, data) in bytes.iter_mut().enumerate() {
        data[4..8].copy_from_slice(&(index as i32 - 1).max(0).to_le_bytes());
        for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
            data[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
        }
    }
    bytes[0][14] = 3;
    bytes[0][15] = 0;
    bytes[1][14] = 1;
    bytes[1][15] = 4;
    bytes[1][0x34..0x38].copy_from_slice(&3f32.to_le_bytes());
    bytes[1][0x68..0x6c].copy_from_slice(&7f32.to_le_bytes());
    bytes[2][14] = 2;
    bytes[2][15] = 1;
    bytes[2][0x34..0x38].copy_from_slice(&5f32.to_le_bytes());

    assert!(composes_hierarchy_matrix(1, 4));
    // USA 23A854: CreateTree gives CLodGroup (1/7) SetStandardParameter, and
    // its type-8 members take the mesh path.
    assert!(composes_hierarchy_matrix(1, 7));
    assert!(composes_hierarchy_matrix(2, 8));
    assert!(!composes_hierarchy_matrix(1, 2));

    let root = NodeMatrices {
        base: [
            [1., 0., 0., 10.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ],
        world: IDENTITY,
    };
    let matrices = evaluate_tree(&borrow(&bytes), root, ScaleFlagMode::ForceInherit, 8)?;
    let parent =
        matrices[1].ok_or_else(|| std::io::Error::other("category 1 type 4 unresolved"))?;
    let child = matrices[2].ok_or_else(|| std::io::Error::other("child unresolved"))?;
    assert_eq!(parent.base[0][3], 13.);
    assert_eq!(parent.base[1][3], 0.);
    // The node's own pivot reaches its world matrix only.
    assert_eq!(parent.world[0][3], 13.);
    assert_eq!(parent.world[1][3], 7.);
    assert_eq!(child.base[0][3], 18.);
    assert_eq!(child.world[0][3], 18.);
    assert_eq!(child.world[1][3], 0.);

    let mut plain = bytes.clone();
    plain[1][14] = 0;
    plain[1][15] = 6;
    let reference = evaluate_tree(&borrow(&plain), root, ScaleFlagMode::ForceInherit, 8)?;
    let reference = reference[2].ok_or_else(|| std::io::Error::other("reference unresolved"))?;
    assert_eq!(child.base, reference.base);
    assert_eq!(child.world, reference.world);

    // A CLodGroup parent is a standard hierarchical object, and a type-8
    // member under it composes like the type-1 child.
    let mut lod = bytes.clone();
    lod[1][15] = 7;
    lod[2][15] = 8;
    let lod = evaluate_tree(&borrow(&lod), root, ScaleFlagMode::ForceInherit, 8)?;
    let member = lod[2].ok_or_else(|| std::io::Error::other("lod member unresolved"))?;
    assert_eq!(member.base, child.base);
    assert_eq!(member.world, child.world);
    Ok(())
}

/// Real-asset coverage for the class. Skips with a printed reason when
/// `LYCORIS_GAME_PATH` is unset or absent; no game bytes enter the repository.
///
/// Map 312 is disk 518; its slot-3 chain's only `FSS` tree is segment 128, and
/// node 45 (category 2, type 1) is parented to node 44 (category 1, type 4).
#[test]
fn map_three_twelve_evaluates_its_category_one_parent() -> std::io::Result<()> {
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
    let limit = DEFAULT_READ_LIMIT as usize;
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let archive =
        lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), 312, limit)?
            .ok_or_else(|| std::io::Error::other("map 312 archive absent"))?;
    assert_eq!(archive.file.disk.0, 518);
    let scene = archive
        .decode_attachment(3, limit)?
        .ok_or_else(|| std::io::Error::other("map 312 has no slot 3 chain"))?;
    let segments = lycoris_formats::chain::segments(&scene, 65536)?;
    let segment = segments
        .get(128)
        .ok_or_else(|| std::io::Error::other("map 312 segment 128 absent"))?;
    assert_eq!(segment.magic, *b"FSS\0");
    let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
    let node44 = &tree.nodes[44];
    let node45 = &tree.nodes[45];
    assert_eq!((node44.category(), node44.node_type()), (1, 4));
    assert_eq!((node45.category(), node45.node_type()), (2, 1));
    assert_eq!(node45.parent()?, 44);
    let root = NodeMatrices {
        base: IDENTITY,
        world: IDENTITY,
    };
    let matrices = evaluate_tree(&tree, root, ScaleFlagMode::ForceInherit, 65536)?;
    let parent = matrices[44].ok_or_else(|| std::io::Error::other("node 44 unresolved"))?;
    let child = matrices[45].ok_or_else(|| std::io::Error::other("node 45 unresolved"))?;
    assert!(parent.world.iter().flatten().all(|v| v.is_finite()));
    assert!(child.world.iter().flatten().all(|v| v.is_finite()));
    // Node 44 is authored away from the origin, so it really does move node 45.
    assert!(
        parent.base[0][3].abs() + parent.base[1][3].abs() + parent.base[2][3].abs() > 0.,
        "node 44 is authored at a nonzero position"
    );
    // Node 45 is exactly `compose_node` over node 44's base: the class adds no
    // extra term of its own.
    let composed = lycoris_assets::transform::compose_node(
        node45.local_transform()?,
        node45.pivot_transform()?,
        Some(&parent.base),
        node45.authored_render_flags()?,
        ScaleFlagMode::ForceInherit,
    )?;
    assert_eq!(child.base, composed.base);
    assert_eq!(child.world, composed.world);
    // Every other category-1/type-4 node of this tree resolves too.
    for (index, node) in tree.nodes.iter().enumerate() {
        if (node.category(), node.node_type()) == (1, 4) {
            assert!(matrices[index].is_some(), "node {index} unresolved");
        }
    }
    Ok(())
}
