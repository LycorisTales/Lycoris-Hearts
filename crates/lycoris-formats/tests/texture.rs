use lycoris_formats::{chain::Segment, texture::entries};
fn fixture() -> Vec<u8> {
    let mut bytes = vec![0; 512];
    bytes[0x118..0x11c].copy_from_slice(&0x70u32.to_le_bytes());
    bytes[0x150..0x154].copy_from_slice(&1u32.to_le_bytes());
    bytes[0x184..0x186].copy_from_slice(&4u16.to_le_bytes());
    bytes[0x186..0x188].copy_from_slice(&7u16.to_le_bytes());
    bytes[0x1a8..0x1ac].copy_from_slice(&(-320i32).to_le_bytes());
    bytes
}
fn segment(data: &[u8]) -> Segment<'_> {
    Segment {
        magic: *b"FPS\0",
        offset: 0x100,
        previous_size: 0,
        next_delta: 0,
        data: &data[0x100..],
    }
}
#[test]
fn material_id_resolves_shared_fis_without_using_list_position() -> std::io::Result<()> {
    let mut data = fixture();
    data[0x30..0x34].copy_from_slice(b"FIS\0");
    data[0x4c..0x50].copy_from_slice(&0x20u32.to_le_bytes());
    data[0x60..0x64].copy_from_slice(&[1, 0, 1, 0]);
    data[0x64..0x68].copy_from_slice(&4u32.to_le_bytes());
    data[0x68..0x6c].copy_from_slice(&0x30u32.to_le_bytes());
    data[0xf0..0xf4].copy_from_slice(&[1, 2, 3, 128]);
    let mut list = entries(&data, &segment(&data), 1)?;
    let entry = lycoris_formats::texture::by_id(&list, 7)?;
    let image = entry.decode_rgba(&data, 123, 64, 1, 0)?;
    assert_eq!(image.dimensions, [1, 1]);
    assert_eq!(image.pixels, vec![[1, 2, 3, 128]]);
    let mut model = lycoris_formats::model::Prepared {
        meshes: Vec::new(),
        materials: Vec::new(),
        outgoing: Default::default(),
    };
    for _ in 0..2 {
        model.materials.push(lycoris_formats::fps::DrawRecord {
            offset: 0,
            raw: &[],
            texture: [7, 0],
            second_texture: None,
        });
    }
    let limits = lycoris_formats::model::TextureLimits {
        image_bytes: 64,
        total_pixels: 1,
        vram_bytes: 0,
    };
    let assets = model.decode_textures(&data, &list, limits)?;
    assert_eq!(assets.assets.len(), 1);
    assert_eq!(assets.materials, vec![[Some(0), None]; 2]);
    assert_eq!(
        assets.assets[0]
            .decoded
            .as_ref()
            .map(|v| v.pixels.as_slice()),
        Ok(&[[1, 2, 3, 128]][..])
    );
    let exhausted = model.decode_textures(
        &data,
        &list,
        lycoris_formats::model::TextureLimits {
            total_pixels: 0,
            ..limits
        },
    )?;
    assert!(exhausted.assets[0].decoded.is_err());
    assert!(entry.decode_rgba(&data, 0, 64, 0, 0).is_err());
    assert!(lycoris_formats::texture::by_id(&list, 0).is_err());
    assert!(lycoris_formats::texture::by_id(&list, u32::MAX).is_err());
    list.extend(entries(&data, &segment(&data), 1)?);
    assert!(lycoris_formats::texture::by_id(&list, 7).is_err());
    Ok(())
}
