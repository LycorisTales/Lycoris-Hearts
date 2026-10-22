use lycoris_assets::visibility::{VisibilityNode, inherited, set_local};

#[test]
fn spf_sets_visibility_before_installing_parent_and_replaces_flags() -> std::io::Result<()> {
    use lycoris_assets::{transform::ScaleFlagMode, visibility::load_spf_visibility};
    use lycoris_formats::ssf::Node;
    let mut bytes = [0u8; 0x90];
    bytes[15] = 1;
    bytes[0x14..0x16].copy_from_slice(&0x200u16.to_le_bytes());
    bytes[0x1c..0x20].copy_from_slice(&0x987bu32.to_le_bytes());
    bytes[0x20..0x24].copy_from_slice(&0.6f32.to_le_bytes());
    let mut nodes = [VisibilityNode::plain_hierarchy(); 2];
    nodes[0].local = 0.0;
    nodes[1].object_flags = 0xffff;
    load_spf_visibility(
        &mut nodes,
        1,
        &Node {
            offset: 0,
            data: &bytes,
            name: None,
        },
        &[Some(0), Some(1)],
        ScaleFlagMode::Authored,
        2,
    )?;
    assert_eq!(
        nodes[1].object_flags,
        2 | 0x800 | 0x4000 | 0x1000 | 4 | 0x80 | 0x100 | 0x200 | 0x20
    );
    assert_eq!(nodes[1].parent, Some(0));
    assert_eq!(nodes[1].hierarchy_flags, 0x200);
    assert_eq!(inherited(&nodes, 1, 2)?, 0.0);
    // A later terrain visibility call sees the newly installed hidden parent.
    set_local(&mut nodes, 1, 1.0, 2)?;
    assert_ne!(nodes[1].object_flags & 0x40, 0);
    bytes[0x1c] |= 0x80;
    assert!(
        load_spf_visibility(
            &mut nodes,
            1,
            &Node {
                offset: 0,
                data: &bytes,
                name: None
            },
            &[Some(0), Some(1)],
            ScaleFlagMode::Authored,
            2
        )
        .is_err()
    );
    Ok(())
}

fn node(local: f32, parent: Option<usize>) -> VisibilityNode {
    VisibilityNode {
        local,
        parent,
        hierarchy_flags: 0x200,
        object_flags: 0x8120,
    }
}

#[test]
fn setter_uses_self_inherited_product_and_preserves_other_objects() -> std::io::Result<()> {
    let mut nodes = [node(1.0, None), node(1.0, Some(0)), node(1.0, Some(1))];
    set_local(&mut nodes, 1, 0.6, 3)?;

    assert_eq!(nodes[1].object_flags, 0x8160);
    assert_eq!(nodes[2].object_flags, 0x8120);
    assert_eq!(inherited(&nodes, 2, 3)?, 0.6);
    set_local(&mut nodes, 1, 1.0, 3)?;
    assert_eq!(nodes[1].object_flags, 0x8120);
    nodes[0].local = 0.5;
    set_local(&mut nodes, 1, 1.0, 3)?;
    assert_eq!(nodes[1].object_flags, 0x8120); // Equality is visible.
    nodes[0].local = 0.49;
    set_local(&mut nodes, 1, 1.0, 3)?;
    assert_eq!(nodes[1].object_flags, 0x8160);
    Ok(())
}

#[test]
fn malformed_hierarchies_are_bounded_and_failed_setters_do_not_commit() -> std::io::Result<()> {
    let mut nodes = [node(1.0, Some(1)), node(1.0, Some(0))];
    assert!(set_local(&mut nodes, 0, 0.25, 100).is_err());
    assert_eq!(nodes[0].local, 1.0);
    nodes[1].parent = None;
    assert!(inherited(&nodes, 0, 1).is_err());
    assert_eq!(inherited(&nodes, 0, 2)?, 1.0);
    nodes[0].parent = Some(99);
    assert!(inherited(&nodes, 0, 3).is_err());
    assert!(set_local(&mut nodes, 99, 0.0, 3).is_err());
    assert!(set_local(&mut nodes, 1, f32::NAN, 3).is_err());
    nodes[0].parent = Some(1);
    nodes[1].local = f32::MAX;
    assert!(set_local(&mut nodes, 0, 2.0, 3).is_err());
    assert_eq!(nodes[0].local, 1.0);
    Ok(())
}
