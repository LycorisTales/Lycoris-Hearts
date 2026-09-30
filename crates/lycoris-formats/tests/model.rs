use lycoris_formats::{
    chain::segments,
    model::{Limits, prepare},
};
#[test]
fn texture_reference_cache_preserves_unresolved_slots() -> std::io::Result<()> {
    let data = fixture(false);
    let header = lycoris_formats::fps::DrawRecord::read_at(&data, 0xb0)?;
    let mut second = lycoris_formats::fps::DrawRecord::read_at(&data, 0xb0)?;
    second.second_texture = Some([99, 2]);
    let model = lycoris_formats::model::Prepared {
        meshes: Vec::new(),
        materials: vec![header, second],
        outgoing: Default::default(),
    };
    let result = model.decode_textures(
        &data,
        &[],
        lycoris_formats::model::TextureLimits {
            image_bytes: 1024,
            total_pixels: 1024,
            vram_bytes: 1024,
        },
    )?;
    assert_eq!(result.assets.len(), 2);
    assert_eq!(result.materials, vec![[Some(0), None], [Some(0), Some(1)]]);
    assert_eq!(result.assets[0].reference, [7, 0]);
    assert!(result.assets[0].decoded.is_err());
    assert!(result.assets[1].decoded.is_err());
    Ok(())
}

fn fixture(listed: bool) -> Vec<u8> {
    let mut data = vec![0u8; 0x400];
    data[..4].copy_from_slice(b"FPS\0");
    data[4..8].copy_from_slice(&0x3f0u32.to_le_bytes());
    data[0x44..0x48].copy_from_slice(&2u32.to_le_bytes());
    if listed {
        data[0x48..0x4c].copy_from_slice(&0x360u32.to_le_bytes());
        data[0x370..0x374].copy_from_slice(&1u32.to_le_bytes());
        data[0x374..0x378].copy_from_slice(&10u32.to_le_bytes());
    }
    for offset in [0x70, 0x1f0] {
        data[offset + 4..offset + 6].copy_from_slice(&0x180u16.to_le_bytes());
        data[offset + 0x18..offset + 0x1a].copy_from_slice(&0x144u16.to_le_bytes());
        let packet = offset + 0x140;
        data[packet..packet + 4].copy_from_slice(&0x69030000u32.to_le_bytes());
        for (index, value) in [0i16, 0, 0, 16, 0, 0, 0, 16, 0].into_iter().enumerate() {
            data[packet + 4 + index * 2..packet + 6 + index * 2]
                .copy_from_slice(&value.to_le_bytes());
        }
    }
    data[0x84..0x86].copy_from_slice(&1u16.to_le_bytes());
    data[0x138..0x13c].copy_from_slice(&7u32.to_le_bytes());
    data
}
#[test]
fn preparation_retains_shared_listed_or_inline_material_and_total_budgets() -> std::io::Result<()> {
    for listed in [false, true] {
        let data = fixture(listed);
        let chain = segments(&data, 1)?;
        let limits = Limits {
            records: 2,
            vertices: 6,
            triangles: 2,
        };
        let result = prepare(&chain[0], 16.0, Default::default(), limits)?;
        assert_eq!(result.materials.len(), 1);
        assert_eq!(result.materials[0].texture, [7, 0]);
        assert_eq!(
            result
                .meshes
                .iter()
                .map(|mesh| mesh.material)
                .collect::<Vec<_>>(),
            vec![Some(0), Some(0)]
        );
        assert_eq!(result.meshes[1].geometry.positions[1], [1.0, 0.0, 0.0]);
        assert_eq!(result.meshes[0].geometry.triangles.len(), 1);
        assert!(
            prepare(
                &chain[0],
                16.0,
                Default::default(),
                Limits {
                    vertices: 5,
                    ..limits
                }
            )
            .is_err()
        );
        assert!(
            prepare(
                &chain[0],
                16.0,
                Default::default(),
                Limits {
                    triangles: 1,
                    ..limits
                }
            )
            .is_err()
        );
    }
    let mut data = fixture(false);
    data[0x84..0x86].fill(0);
    let chain = segments(&data, 1)?;
    let result = prepare(
        &chain[0],
        16.0,
        Default::default(),
        Limits {
            records: 2,
            vertices: 6,
            triangles: 2,
        },
    )?;
    assert!(result.materials.is_empty());
    assert!(result.meshes.iter().all(|mesh| mesh.material.is_none()));
    Ok(())
}
