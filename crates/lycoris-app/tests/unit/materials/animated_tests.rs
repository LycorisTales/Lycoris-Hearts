use super::*;

#[test]
fn posed_rgba_rebuilds_from_source_even_when_authored_alpha_is_zero() -> io::Result<()> {
    use lycoris_formats::{chain::Segment, fps::Geometry, physique};
    let mut bytes = vec![0u8; 80];
    bytes[0..4].copy_from_slice(b"IDOM");
    bytes[16..18].copy_from_slice(&1u16.to_le_bytes());
    bytes[18..20].copy_from_slice(&1u16.to_le_bytes());
    bytes[20..24].copy_from_slice(&48u32.to_le_bytes());
    for i in 0..3 {
        bytes[24 + i * 4..28 + i * 4].copy_from_slice(&1f32.to_bits().to_le_bytes());
    }
    let segment = Segment {
        magic: *b"IDOM",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    let parsed = physique::parse_rgba(&segment, physique::ModifierLimits::default())?;
    let tint = RgbaTint {
        mesh_segment: 0,
        owner_tree_offset: 0,
        owner_node: 0,
        initial: parsed.initial,
        selection: parsed.selection,
    };
    let geometry = Geometry {
        record_offset: 0,
        positions: vec![[0.; 3]],
        triangles: vec![],
        colours: Some(vec![[128, 64, 32, 128]]),
        normals: None,
        uvs: None,
    };
    assert_eq!(
        record_colours(&geometry, 0, Some(&tint))?,
        [[128, 64, 32, 0]]
    );
    let pose = lycoris_render::pose::NodePose {
        rgba_alpha: Some(0.5),
        ..Default::default()
    };
    assert_eq!(
        record_colours_posed(&geometry, 0, Some(&tint), Some(pose))?,
        [[128, 64, 32, 64]]
    );
    Ok(())
}
