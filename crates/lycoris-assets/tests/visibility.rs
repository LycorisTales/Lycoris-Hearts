use lycoris_assets::visibility::{VisibilityNode, inherited, set_local};

#[test]
fn clone_copies_final_flags_after_destination_visibility_evaluation() -> std::io::Result<()> {
    let mut nodes = [VisibilityNode::plain_hierarchy(); 3];
    nodes[0].local = 0.0;
    nodes[1] = VisibilityNode {
        local: 0.6,
        parent: None,
        hierarchy_flags: 0x123,
        object_flags: 0x8020,
    };
    nodes[2].parent = Some(0);
    nodes[2].hierarchy_flags = 0x200;
    lycoris_assets::visibility::clone_visibility(&mut nodes, 2, 1, 3)?;
    assert_eq!(nodes[2].object_flags, 0x8020);
    assert_eq!(nodes[2].local, 0.6);
    assert_eq!(nodes[2].parent, None);
    assert_eq!(nodes[2].hierarchy_flags, 0x123);
    Ok(())
}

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

#[test]
fn plain_fss_loader_uses_current_handler_and_separate_visibility_flags() -> std::io::Result<()> {
    use lycoris_assets::{transform::ScaleFlagMode, visibility::load_plain_hierarchy};
    use lycoris_formats::ssf::Node;
    let mut bytes = [0u8; 0x90];
    bytes[15] = 9;
    bytes[0x14..0x16].copy_from_slice(&0x200u16.to_le_bytes());
    bytes[0x1c..0x20].copy_from_slice(&8u32.to_le_bytes());
    bytes[0x20..0x24].copy_from_slice(&1.0f32.to_le_bytes());
    let mut nodes = [VisibilityNode::plain_hierarchy(); 2];
    nodes[0].local = 0.25;
    load_plain_hierarchy(
        &mut nodes,
        1,
        &Node {
            offset: 0,
            data: &bytes,
            name: None,
        },
        &[Some(0), Some(1)],
        ScaleFlagMode::ForceInherit,
        2,
    )?;
    assert_eq!(nodes[1].parent, Some(0));
    assert_eq!(nodes[1].hierarchy_flags, 0x3c0);
    assert_eq!(nodes[1].object_flags, 0x70);
    // The same file parent can still be null in the handler at load time.
    load_plain_hierarchy(
        &mut nodes,
        1,
        &Node {
            offset: 0,
            data: &bytes,
            name: None,
        },
        &[None, Some(1)],
        ScaleFlagMode::Authored,
        2,
    )?;
    assert_eq!(nodes[1].parent, None);
    assert_eq!(nodes[1].hierarchy_flags, 0x200);
    assert_eq!(nodes[1].object_flags, 0x30);
    // Negative file parent preserves the object's existing parent pointer.
    nodes[1].parent = Some(0);
    bytes[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    load_plain_hierarchy(
        &mut nodes,
        1,
        &Node {
            offset: 0,
            data: &bytes,
            name: None,
        },
        &[],
        ScaleFlagMode::Authored,
        2,
    )?;
    assert_eq!(nodes[1].parent, Some(0));
    assert_eq!(nodes[1].object_flags, 0x70);
    // Bit 8 absent does not clear a flag already enabled by the object owner.
    bytes[0x1c] = 0;
    load_plain_hierarchy(
        &mut nodes,
        1,
        &Node {
            offset: 0,
            data: &bytes,
            name: None,
        },
        &[],
        ScaleFlagMode::Authored,
        2,
    )?;
    assert_eq!(nodes[1].object_flags, 0x70);
    bytes[4..8].copy_from_slice(&99i32.to_le_bytes());
    assert!(
        load_plain_hierarchy(
            &mut nodes,
            1,
            &Node {
                offset: 0,
                data: &bytes,
                name: None
            },
            &[],
            ScaleFlagMode::Authored,
            2
        )
        .is_err()
    );
    assert_eq!(nodes[1].parent, Some(0));
    bytes[15] = 1;
    assert!(
        load_plain_hierarchy(
            &mut nodes,
            1,
            &Node {
                offset: 0,
                data: &bytes,
                name: None
            },
            &[],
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
fn inheritance_termination_and_threshold_gate() -> std::io::Result<()> {
    let mut nodes = [node(0.0, None), node(1.0, Some(0))];
    nodes[1].hierarchy_flags = 0;
    set_local(&mut nodes, 1, 0.5, 1)?;
    assert_eq!(inherited(&nodes, 1, 1)?, 0.5);
    assert_eq!(nodes[1].object_flags, 0x8120);
    nodes[1].object_flags = 0x8100;
    set_local(&mut nodes, 1, 0.0, 1)?;
    assert_eq!(nodes[1].object_flags, 0x8100);
    nodes[1].object_flags |= 0x40;
    set_local(&mut nodes, 1, 1.0, 1)?;
    assert_eq!(nodes[1].object_flags, 0x8140);

    set_local(&mut nodes, 0, 0.6, 1)?;
    assert_eq!(nodes[0].object_flags, 0x8120);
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

#[test]
fn the_category_one_hierarchy_branch_loads_no_visibility() -> std::io::Result<()> {
    use lycoris_assets::{transform::ScaleFlagMode, visibility::load_plain_hierarchy};
    use lycoris_formats::ssf::Node;
    let mut bytes = [0u8; 0x90];
    bytes[14] = 1;
    bytes[15] = 4;
    bytes[0x14..0x16].copy_from_slice(&0x200u16.to_le_bytes());
    // Both of the two steps this branch omits are armed in the record.
    bytes[0x1c..0x20].copy_from_slice(&8u32.to_le_bytes());
    bytes[0x20..0x24].copy_from_slice(&0.125f32.to_le_bytes());
    let node = Node {
        offset: 0,
        data: &bytes,
        name: None,
    };
    let mut nodes = [VisibilityNode::plain_hierarchy(); 2];
    nodes[0].local = 0.25;
    load_plain_hierarchy(
        &mut nodes,
        1,
        &node,
        &[Some(0), Some(1)],
        ScaleFlagMode::ForceInherit,
        2,
    )?;
    assert_eq!(nodes[1].parent, Some(0));
    assert_eq!(nodes[1].hierarchy_flags, 0x3c0);

    assert_eq!(nodes[1].local, 1.0);
    assert_eq!(nodes[1].object_flags, 0x10);

    // The identical record on the type-9 branch takes both omitted steps, so
    // the difference is the class, not the file.
    let mut plain = bytes;
    plain[14] = 0;
    plain[15] = 9;
    let mut sixes = [VisibilityNode::plain_hierarchy(); 2];
    sixes[0].local = 0.25;
    load_plain_hierarchy(
        &mut sixes,
        1,
        &Node {
            offset: 0,
            data: &plain,
            name: None,
        },
        &[Some(0), Some(1)],
        ScaleFlagMode::ForceInherit,
        2,
    )?;
    assert_eq!(sixes[1].local, 0.125);
    assert_eq!(sixes[1].object_flags, 0x70);
    Ok(())
}

use lycoris_assets::visibility::{ZONE_NAME_LIMIT, zone_hides, zone_membership};

#[test]
fn zone_membership_matches_the_engines_prefix_and_digit_scan() {
    assert_eq!(zone_membership(b"EVA_kabe01\0", 0), None);
    assert_eq!(zone_membership(b"zone1_wall\0", 1), None);
    assert!(!zone_hides(b"EVA_kabe01\0", 3));

    assert_eq!(zone_membership(b"Zone1_wall\0", 1), Some(true));
    assert_eq!(zone_membership(b"Zone1_wall\0", 2), Some(false));
    assert!(zone_hides(b"Zone1_wall\0", 2));
    assert!(!zone_hides(b"Zone1_wall\0", 1));

    assert_eq!(zone_membership(b"Zone12_wall\0", 1), Some(true));
    assert_eq!(zone_membership(b"Zone12_wall\0", 2), Some(true));
    assert_eq!(zone_membership(b"Zone12_wall\0", 3), Some(false));

    // No separator at all: the scan runs to the sixteenth character.
    assert_eq!(zone_membership(b"Zone7\0", 7), Some(true));
    assert_eq!(zone_membership(b"Zone7\0", 8), Some(false));

    let mut long = *b"Zone000000000000";
    assert_eq!(long.len(), ZONE_NAME_LIMIT);
    long[ZONE_NAME_LIMIT - 1] = b'5';
    assert_eq!(zone_membership(&long, 5), Some(true));
    let mut past = Vec::from(b"Zone000000000000".as_slice());
    past.push(b'5');
    assert_eq!(zone_membership(&past, 5), Some(false));

    // A non-digit never matches a small zone number: `c - '0'` wraps.
    assert_eq!(zone_membership(b"ZoneA_wall\0", 0), Some(false));
    assert_eq!(zone_membership(b"ZoneA_wall\0", 17), Some(true));

    // The `"Zone"` prefix alone, with nothing after it, is a member of nothing.
    assert_eq!(zone_membership(b"Zone\0", 0), Some(false));
    assert_eq!(zone_membership(b"Zone_", 0), Some(false));
}
