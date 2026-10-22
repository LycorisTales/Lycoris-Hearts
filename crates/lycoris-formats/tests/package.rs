use lycoris_formats::package::Inventory;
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
