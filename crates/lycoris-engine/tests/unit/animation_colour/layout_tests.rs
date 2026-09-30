use super::*;
fn fss() -> Vec<u8> {
    let mut payload = Vec::new();
    for v in [2u32, 1, 3, 3] {
        payload.extend_from_slice(&v.to_le_bytes());
    }
    for i in 0..3 {
        let mut n = [0u8; 160];
        n[..2].copy_from_slice(&160u16.to_le_bytes());
        n[2..4].copy_from_slice(&144u16.to_le_bytes());
        n[4..8].copy_from_slice(&(-1i32).to_le_bytes());
        n[15] = if i == 0 { 10 } else { 1 };
        n[144..148].copy_from_slice(if i == 0 { b"emit" } else { b"mesh" });
        // Node2 reuses node1's geometry handler, but owns its colour quad.
        if i == 2 {
            n[0x18..0x1c].copy_from_slice(&1u32.to_le_bytes());
        }
        payload.extend_from_slice(&n);
    }
    payload.extend_from_slice(&1u32.to_le_bytes());
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    package.extend_from_slice(&[0; 8]);
    package.extend_from_slice(&payload);
    package
}
#[test]
fn shared_geometry_and_equal_node_ordinals_do_not_alias_colour_objects() -> io::Result<()> {
    let mut bytes = fss();
    let next = bytes.len();
    bytes[12..16].copy_from_slice(&(next as u32).to_le_bytes());
    bytes.extend_from_slice(&fss());
    let layout = ColourModelLayout::from_package(&bytes)?;
    assert_eq!(layout.nodes.len(), 6);
    for base in [0, 3] {
        assert!(matches!(
            layout.nodes[base].destination,
            ColourDestination::ParticleEngine(_)
        ));
        assert!(matches!(
            layout.nodes[base + 1].destination,
            ColourDestination::Mesh(_)
        ));
        assert!(matches!(
            layout.nodes[base + 2].destination,
            ColourDestination::Mesh(_)
        ));
        assert_ne!(layout.nodes[base + 1].object, layout.nodes[base + 2].object);
    }
    assert_eq!(layout.nodes[1].object.node, layout.nodes[4].object.node);
    assert_ne!(
        layout.nodes[1].object.tree_offset,
        layout.nodes[4].object.tree_offset
    );
    assert!(ColourModelLayout::from_package(&bytes[..bytes.len() - 1]).is_err());
    Ok(())
}
