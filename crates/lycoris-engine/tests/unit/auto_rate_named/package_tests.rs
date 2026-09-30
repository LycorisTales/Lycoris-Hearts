use super::*;
fn fss() -> Vec<u8> {
    let mut payload = Vec::new();
    for word in [2u32, 1, 2, 3] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    for (kind, name) in [(1u8, b"arm" as &[u8]), (10u8, b"emit" as &[u8])] {
        let mut node = [0u8; 192];
        node[..2].copy_from_slice(&192u16.to_le_bytes());
        node[2..4].copy_from_slice(&144u16.to_le_bytes());
        node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
        node[15] = kind;
        node[144..144 + name.len()].copy_from_slice(name);
        payload.extend_from_slice(&node);
    }
    payload.extend_from_slice(&1u32.to_le_bytes());
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    package.extend_from_slice(&[0; 8]);
    package.extend_from_slice(&payload);
    package
}
#[test]
fn type8_source_has_distinct_renderer_destination() -> io::Result<()> {
    let mut package = fss();
    // FSS header (16), source header (16), first node (192), type byte (15).
    package[16 + 16 + 192 + 15] = 8;
    let layout = AutoRateModelLayout::from_package(&package)?;
    assert_eq!(layout.nodes[1].class, AutoRateNodeClass::Renderer);
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"emit");
    assert_eq!(
        layout
            .select_for(name, 0, AutoRateChannel::PaletteMorph)
            .unwrap(),
        [1]
    );
    assert_eq!(
        layout
            .select_for(name, 0, AutoRateChannel::ColorRate)
            .unwrap(),
        [1]
    );
    Ok(())
}

#[test]
fn source_chain_preserves_native_handler_ordinals() -> io::Result<()> {
    let mut bytes = fss();
    let next = bytes.len() as u32;
    bytes[12..16].copy_from_slice(&next.to_le_bytes());
    bytes.extend_from_slice(&fss());
    let layout = AutoRateModelLayout::from_package(&bytes)?;
    assert_eq!(layout.nodes.len(), 4);
    let mut name = [0; 16];
    name[..3].copy_from_slice(b"arm");
    assert_eq!(layout.select(name, 0).unwrap(), [0, 2]);
    assert_eq!(layout.select(name, 0x0400_0000).unwrap(), [1, 3]);
    Ok(())
}
