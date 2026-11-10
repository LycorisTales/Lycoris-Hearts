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
    // CreateTree's shadow branches (USA 23AB44 volume, 23AC98 projected)
    // rejoin the ordinary SPF path at 23ADC0: a shadow-flagged record loads
    // the same visibility fields instead of being refused.
    bytes[0x1c] |= 0x80;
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
        nodes[1].object_flags & !0x40,
        2 | 0x800 | 0x4000 | 0x1000 | 4 | 0x80 | 0x100 | 0x200 | 0x20
    );
    Ok(())
}

fn record(category: u8, node_type: u8, parent: i32, attributes: u32, local: f32) -> [u8; 0x90] {
    let mut bytes = [0u8; 0x90];
    bytes[4..8].copy_from_slice(&parent.to_le_bytes());
    bytes[14] = category;
    bytes[15] = node_type;
    bytes[0x14..0x16].copy_from_slice(&0x200u16.to_le_bytes());
    bytes[0x1c..0x20].copy_from_slice(&attributes.to_le_bytes());
    bytes[0x20..0x24].copy_from_slice(&local.to_le_bytes());
    bytes
}

/// CSsfHandler::CreateTree USA 23C0C8 (type 10 CParticleEmitter): only
/// SetStandardParameter and the `+0x6c` ORs for attributes 0x10/0x20/0x40/8;
/// no SetVisibility, so `+0x200` keeps CHierarchicalObject's 1.0 (1CEFF0) and
/// a mesh child under it inherits 1.0, not the record's +0x20. Map 671's
/// P_electoro01 (attributes 0x1004, parent EVA_stand01) is this class.
#[test]
fn particle_emitter_loads_standard_parameters_without_set_visibility() -> std::io::Result<()> {
    use lycoris_assets::{transform::ScaleFlagMode, visibility::load_object_visibility};
    use lycoris_formats::ssf::Node;
    let emitter = record(0, 10, 0, 0x1004 | 0x10 | 0x20 | 0x40 | 8, 0.0);
    let mut nodes = [VisibilityNode::plain_hierarchy(); 2];
    let handler = [Some(0), Some(1)];
    let load_with = |nodes: &mut [VisibilityNode], data: &[u8], payload: u8| {
        load_object_visibility(
            nodes,
            1,
            &Node {
                offset: 0,
                data,
                name: None,
            },
            &handler,
            ScaleFlagMode::Authored,
            2,
            payload,
        )
    };
    let load = |nodes: &mut [VisibilityNode], data: &[u8]| load_with(nodes, data, 0);
    load(&mut nodes, &emitter)?;
    assert_eq!(nodes[1].local, 1.0);
    assert_eq!(nodes[1].object_flags, 0x10 | 0x80 | 0x100 | 0x200 | 0x20);
    assert_eq!(nodes[1].parent, Some(0));
    assert_eq!(nodes[1].hierarchy_flags, 0x200);
    // 23C210: a non-zero payload byte +0x2c adds bit 4.
    let mut nodes = [VisibilityNode::plain_hierarchy(); 2];
    load_with(&mut nodes, &emitter, 1)?;
    assert_eq!(
        nodes[1].object_flags,
        0x10 | 0x80 | 0x100 | 0x200 | 0x20 | 4
    );
    // Other classes ignore the byte.
    let mut nodes = [VisibilityNode::plain_hierarchy(); 2];
    load_with(&mut nodes, &record(0, 12, 0, 0, 0.0), 1)?;
    assert_eq!(nodes[1].object_flags, 0x10);

    // Type 12 (23C648), category 1 types 4/7 (23A770/23A800) and type 5
    // (23BF40): parent and hierarchy flags only.
    for (category, node_type) in [(0, 12), (2, 5), (1, 4), (1, 7)] {
        let mut nodes = [VisibilityNode::plain_hierarchy(); 2];
        load(&mut nodes, &record(category, node_type, 0, 0xff, 0.0))?;
        assert_eq!(nodes[1].local, 1.0);
        assert_eq!(nodes[1].object_flags, 0x10);
        assert_eq!(nodes[1].parent, Some(0));
    }

    // Type 8 (23B3A8): SetStandardParameter (23B868) before SetVisibility
    // (23B874), so the hidden parent is already inherited at load.
    let mut nodes = [VisibilityNode::plain_hierarchy(); 2];
    nodes[0].local = 0.0;
    load(&mut nodes, &record(0, 8, 0, 8 | 1, 1.0))?;
    assert_eq!(nodes[1].object_flags, 0x20 | 2 | 0x40);

    // A class CreateTree builds no hierarchical object for still degrades.
    assert!(load(&mut nodes, &record(0, 3, 0, 0, 1.0)).is_err());
    Ok(())
}

/// CreateTree 23C0C8..23C0F8 forms the payload address as package base +
/// record `+0x08` + 0x10, then reads `+0x2c` at 23C210.
#[test]
fn emitter_payload_byte_reads_package_offset_plus_header_and_2c() {
    use lycoris_assets::visibility::emitter_payload_byte;
    use lycoris_formats::{chain::Segment, ssf::Node};
    let mut package = [0u8; 0x80];
    package[0x40 + 0x10 + 0x2c] = 7;
    let segments = [
        Segment {
            magic: *b"FSS\0",
            offset: 0,
            previous_size: 0,
            next_delta: 0x40,
            data: &package[..0x40],
        },
        Segment {
            magic: *b"XXXX",
            offset: 0x40,
            previous_size: 0,
            next_delta: 0,
            data: &package[0x40..],
        },
    ];
    let mut emitter = record(0, 10, 0, 0, 0.0);
    emitter[8..12].copy_from_slice(&0x40u32.to_le_bytes());
    let read = |data: &[u8]| {
        emitter_payload_byte(
            &Node {
                offset: 0,
                data,
                name: None,
            },
            &segments,
        )
    };
    assert_eq!(read(&emitter[..]), 7);
    // Outside every segment: the bit stays clear rather than refusing.
    emitter[8..12].copy_from_slice(&0x1000u32.to_le_bytes());
    assert_eq!(read(&emitter[..]), 0);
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
