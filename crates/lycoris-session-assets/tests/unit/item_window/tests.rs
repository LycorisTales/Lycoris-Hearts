use super::*;

#[test]
fn message_collections_share_their_own_local_glyph_artwork() -> io::Result<()> {
    use lycoris_core::GameBuild;
    let make = |ink: u8| {
        let mut bytes = vec![0u8; 36 + 512];
        bytes[..4].copy_from_slice(b"RMF1");
        bytes[8..12].copy_from_slice(&512u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&36u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&24u32.to_le_bytes());
        bytes[24..28].copy_from_slice(&1u32.to_le_bytes());
        bytes[32..34].copy_from_slice(&0x8010u16.to_le_bytes());
        bytes[36..].fill(ink);
        bytes
    };
    let first = ItemDescriptions::from_rmf(&make(0x11), GameBuild::Japan)?;
    let second = ItemDescriptions::from_rmf(&make(0x22), GameBuild::Japan)?;
    assert_eq!(first.packet(0), second.packet(0));
    let a = first.local_tiles_arc().unwrap();
    let b = first.local_tiles_arc().unwrap();
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    assert_ne!(a.tile(0), second.local_tiles().unwrap().tile(0));
    Ok(())
}
