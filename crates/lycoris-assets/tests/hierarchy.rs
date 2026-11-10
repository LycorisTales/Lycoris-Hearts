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
    // USA 23C648: a deflector sphere (0/12) takes SetStandardParameter.
    assert!(composes_hierarchy_matrix(0, 12));
    // USA 23D248 / 23D308: CProjector (0x14) and CProjectBox (0x15) take
    // SetStandardParameter; both vtables' +0x60 is MakeMatrix 1CEAF0.
    assert!(composes_hierarchy_matrix(0, 0x14));
    assert!(composes_hierarchy_matrix(2, 0x15));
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
    // member under it lands where the type-1 child does. USA 23B7C8..23B868:
    // the group absorbs its first member's position (AbsorbPosition 1E6C10)
    // and every member's own +0x20 becomes p - p = 0 (CLodObject::SetPosition
    // 23F810), so a second member authored at x = 40 still draws at the first
    // one's spot (map 940's "dummy plane02" beside "tank02").
    let mut lod = bytes.clone();
    lod[1][15] = 7;
    lod[2][15] = 8;
    let mut second = lod[2].clone();
    second[0x34..0x38].copy_from_slice(&40f32.to_le_bytes());
    lod.push(second);
    let lod = evaluate_tree(&borrow(&lod), root, ScaleFlagMode::ForceInherit, 8)?;
    let group = lod[1].ok_or_else(|| std::io::Error::other("lod group unresolved"))?;
    let member = lod[2].ok_or_else(|| std::io::Error::other("lod member unresolved"))?;
    let other = lod[3].ok_or_else(|| std::io::Error::other("second member unresolved"))?;
    assert_eq!(group.base[0][3], 18.);
    assert_eq!(group.world[1][3], 7.);
    assert_eq!(member.base, child.base);
    assert_eq!(member.world, child.world);
    assert_eq!(other.base, child.base);
    Ok(())
}
