use lycoris_formats::package::Inventory;
/// Check the VU1 ITOF4 position divisor and ITOF12 normal/UV divisor.
#[test]
fn vu1_derived_divisors() {
    use lycoris_formats::fps;
    assert_eq!(fps::POSITION_DIVISOR, 16.0);
    assert_eq!(fps::NORMAL_DIVISOR, 4096.0);
    assert_eq!(fps::UV_DIVISOR, 4096.0);
}
#[test]
fn rejects_strip_position_mismatch() -> std::io::Result<()> {
    let mut data = vec![0u8; 256];
    data[..4].copy_from_slice(b"FPS\0");
    data[4..8].copy_from_slice(&240u32.to_le_bytes());
    data[0x44..0x48].copy_from_slice(&1u32.to_le_bytes());
    data[0x74..0x76].copy_from_slice(&64u16.to_le_bytes());
    data[0x88..0x8a].copy_from_slice(&68u16.to_le_bytes());
    data[0x90..0x92].copy_from_slice(&112u16.to_le_bytes());
    data[176..180].copy_from_slice(&[0, 0, 3, 0x68]);
    data[220..224].copy_from_slice(&[0, 0, 1, 0x62]);
    data[224] = 3;
    let inventory = Inventory::read(&data, 10)?;
    assert_eq!(inventory.geometry_records, 1);
    let segments = lycoris_formats::chain::segments(&data, 1)?;
    let records = lycoris_formats::fps::records(&segments[0], 1)?;
    let geometry = records[0].geometry(&data, 16.0, 3, 1)?;
    assert_eq!(geometry.positions, [[0.0; 3]; 3]);
    assert_eq!(geometry.triangles, [[0, 1, 2]]);
    assert!(records[0].geometry(&data, 16.0, 2, 1).is_err());
    assert!(records[0].geometry(&data, 16.0, 3, 0).is_err());
    assert_eq!(inventory.vif_commands.get(&0x68), Some(&1));
    data[224] = 4;
    assert!(Inventory::read(&data, 10).is_err());
    Ok(())
}
#[test]
fn inventories_non_mesh_and_unknown_tags_without_dropping_them() -> std::io::Result<()> {
    let mut data = Vec::new();
    for (tag, next) in [(b"LCTP", 16u32), (b"WCDC", 16), (b"FSS\0", 0)] {
        data.extend_from_slice(tag);
        data.extend_from_slice(&(if next == 0 { 4u32 } else { 0u32 }).to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&next.to_le_bytes());
        if next == 0 {
            data.extend_from_slice(&1u32.to_le_bytes());
        }
    }
    let inventory = Inventory::read(&data, 3)?;
    assert_eq!(inventory.count(b"FPS\0"), 0);
    assert_eq!(inventory.count(b"WCDC"), 1);
    assert_eq!(inventory.count(b"LCTP"), 1);
    assert_eq!(inventory.segments, 3);
    assert!(Inventory::read(&data[..47], 3).is_err());
    Ok(())
}
