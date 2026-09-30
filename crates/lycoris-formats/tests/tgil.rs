use lycoris_formats::tgil;

#[test]
fn light_payload_retains_authored_fields_and_requires_complete_record() -> std::io::Result<()> {
    let mut bytes = [0u8; 0x50];
    bytes[..4].copy_from_slice(&[2, 3, 4, 5]);
    bytes[4..8].copy_from_slice(&123u32.to_le_bytes());
    for (offset, bits) in [
        (8, 0x8000_0000u32),
        (0x14, 0x7fc0_1234),
        (0x24, 0x3f00_0000),
        (0x3c, 50f32.to_bits()),
        (0x34, 0x8000_0001),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&bits.to_le_bytes());
    }
    bytes[0x38..0x3c].copy_from_slice(&[1, 255, 2, 3]);
    bytes[0x40..0x44].copy_from_slice(&[7, 8, 9, 10]);
    bytes[0x4f] = 11;
    let light = tgil::parse(&bytes)?;
    assert_eq!(
        (
            light.kind,
            light.per_object_direction,
            light.distance_attenuation,
            light.guaranteed_row
        ),
        (2, 3, 4, 5)
    );
    assert_eq!(light.target_node, 123);
    assert_eq!(light.colour[0].to_bits(), 0x8000_0000);
    assert_eq!(light.intensity.to_bits(), 0x7fc0_1234);
    assert_eq!(light.authored_cone_coefficients[0], 0.5);
    assert_eq!(light.shadow_weight_scale, 50.);
    assert_eq!(light.group_mask, 0x8000_0001);
    assert_eq!(
        (
            light.attenuation_kind,
            light.casts_shadow,
            light.attenuation_cull,
            light.additional_only
        ),
        (1, 255, 2, 3)
    );
    assert_eq!(
        (light.additional_enabled, light.flag_41, light.require_above),
        (7, 8, 9)
    );
    assert_eq!((light.reserved[0], light.reserved[12]), (10, 11));
    for length in 0..0x50 {
        assert!(tgil::parse(&bytes[..length]).is_err());
    }
    assert!(tgil::parse(&[0; 0x51]).is_err());
    Ok(())
}
