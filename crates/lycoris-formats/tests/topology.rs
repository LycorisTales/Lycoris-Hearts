use lycoris_formats::{topology::triangles, vif::unpack};
#[test]
fn strip_winding_resets_and_checks_budget() -> std::io::Result<()> {
    assert_eq!(
        triangles(&[4, 1, 3], 8, 3)?,
        [[0, 1, 2], [1, 3, 2], [5, 6, 7]]
    );
    assert!(triangles(&[4, 1, 3], 8, 2).is_err());
    assert!(triangles(&[4], 3, 100).is_err());
    assert!(triangles(&[u32::MAX, 1], 0, 100).is_err());
    assert!(triangles(&[0, 1, 2], 3, 0)?.is_empty());
    Ok(())
}
#[test]
fn geometry_conversion_preserves_float_bits_and_signed_fixed() -> std::io::Result<()> {
    let mut bytes = vec![0, 0, 1, 0x64];
    bytes.extend_from_slice(&0x80000000u32.to_le_bytes());
    bytes.extend_from_slice(&0x7fc01234u32.to_le_bytes());
    let p = unpack(&bytes, 0)?.ok_or_else(|| std::io::Error::other("missing"))?;
    let values = p.geometry_values(16.0)?;
    assert_eq!(values[0].to_bits(), 0x80000000);
    assert_eq!(values[1].to_bits(), 0x7fc01234);
    let bytes = [0, 0, 1, 0x65, 0xf0, 0xff, 0x20, 0];
    let p = unpack(&bytes, 0)?.ok_or_else(|| std::io::Error::other("missing"))?;
    assert_eq!(p.geometry_values(16.0)?, [-1.0, 2.0]);
    assert!(p.geometry_values(0.0).is_err());
    Ok(())
}
