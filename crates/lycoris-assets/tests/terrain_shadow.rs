use lycoris_assets::terrain_shadow::*;

#[test]
fn authored_probe_reads_shadow_segment_and_respects_suppressed_attachment() -> std::io::Result<()> {
    let mut node = [0u8; 0xc0];
    node[15] = 1;
    node[0x1c] = 0x80;
    node[8..12].copy_from_slice(&123u32.to_le_bytes());
    let mut bytes = [0u8; 0x2c];
    bytes[0x28..0x2c].copy_from_slice(&17.5f32.to_le_bytes());
    bytes[0x20..0x24].copy_from_slice(&12.5f32.to_le_bytes());
    let segments = [lycoris_formats::chain::Segment {
        magic: *b"FPS\0",
        offset: 123,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    }];
    let read = |data: &[u8], segments: &[lycoris_formats::chain::Segment<'_>]| {
        authored_probe_y_offset(
            &lycoris_formats::ssf::Node {
                offset: 0,
                data,
                name: None,
            },
            segments,
        )
    };
    assert_eq!(read(&node, &segments)?, 17.5);
    let center = |data: &[u8], segments: &[lycoris_formats::chain::Segment<'_>]| {
        authored_bounding_center(
            &lycoris_formats::ssf::Node {
                offset: 0,
                data,
                name: None,
            },
            segments,
        )
    };
    assert_eq!(center(&node, &segments)?, Some([0., 12.5, 0.]));
    assert!(center(&node, &[]).is_err());
    assert!(read(&node, &[]).is_err());
    node[0x18] = 1;
    assert_eq!(center(&node, &[])?, None);
    assert_eq!(read(&node, &[])?.to_bits(), 0);
    Ok(())
}
