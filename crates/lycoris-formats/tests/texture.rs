use lycoris_formats::{
    chain::Segment,
    texture::{ImageReference, entries},
};
#[test]
fn engine_owned_names_precede_database_lookup() {
    use lycoris_formats::texture::NamedTarget;
    assert_eq!(
        NamedTarget::from_name([1182023756, 1]),
        NamedTarget::FilterTexture
    );
    // The filter branch returns before inspecting the second name word.
    assert_eq!(
        NamedTarget::from_name([0x4674404c, 99]),
        NamedTarget::FilterTexture
    );
    assert_eq!(
        NamedTarget::from_name([0x4d6c5073, 3]),
        NamedTarget::Multipass { one_based_index: 3 }
    );
    assert_eq!(
        NamedTarget::from_name([23, 47]),
        NamedTarget::Database([23, 47])
    );
}
fn fixture() -> Vec<u8> {
    let mut bytes = vec![0; 512];
    bytes[0x118..0x11c].copy_from_slice(&0x70u32.to_le_bytes());
    bytes[0x150..0x154].copy_from_slice(&1u32.to_le_bytes());
    bytes[0x184..0x186].copy_from_slice(&4u16.to_le_bytes());
    bytes[0x186..0x188].copy_from_slice(&7u16.to_le_bytes());
    bytes[0x1a8..0x1ac].copy_from_slice(&(-320i32).to_le_bytes());
    bytes
}
#[test]
fn material_rgb24_requires_environment_alpha() -> std::io::Result<()> {
    let mut data = fixture();
    data[0x30..0x34].copy_from_slice(b"FIS\0");
    data[0x4c..0x50].copy_from_slice(&0x20u32.to_le_bytes());
    data[0x60..0x64].copy_from_slice(&[1, 0, 1, 0]);
    data[0x64..0x68].copy_from_slice(&3u32.to_le_bytes());
    data[0x68..0x6c].copy_from_slice(&0x30u32.to_le_bytes());
    data[0x6c..0x6e].copy_from_slice(&1u16.to_le_bytes());
    data[0xf0..0xf3].copy_from_slice(&[1, 2, 3]);
    let list = entries(&data, &segment(&data), 1)?;
    let model = lycoris_formats::model::Prepared {
        meshes: Vec::new(),
        materials: vec![lycoris_formats::fps::DrawRecord {
            offset: 0,
            raw: &[],
            texture: [7, 0],
            second_texture: None,
        }],
        outgoing: Default::default(),
    };
    let limits = lycoris_formats::model::TextureLimits {
        image_bytes: 64,
        total_pixels: 1,
        vram_bytes: 0,
    };
    let unknown = model.decode_textures(&data, &list, limits)?;
    assert!(
        unknown.assets[0]
            .decoded
            .as_ref()
            .is_err_and(|message| message.contains("TEXA"))
    );
    let known = model.decode_textures_with_texa(
        &data,
        &list,
        limits,
        Some(lycoris_formats::gs::Texa::from_raw(73)),
    )?;
    assert_eq!(
        known.assets[0]
            .decoded
            .as_ref()
            .map(|v| v.pixels.as_slice()),
        Ok(&[[1, 2, 3, 73]][..])
    );
    Ok(())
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
#[test]
fn shared_image_can_precede_its_fps_segment() -> std::io::Result<()> {
    let data = fixture();
    let result = entries(&data, &segment(&data), 1)?;
    assert_eq!(result[0].id, 7);
    assert_eq!(result[0].raw, &data[0x180..0x1b0]);
    assert!(matches!(
        result[0].image,
        ImageReference::ClutHeader {
            package_offset: 0x40
        }
    ));
    assert!(entries(&data, &segment(&data), 0).is_err());
    for (at, value) in [
        (0x1a8, (-500i32) as u32),
        (0x180, 0x70),
        (0x150, 2),
        (0x118, 0),
    ] {
        let mut bad = fixture();
        bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
        assert!(entries(&bad, &segment(&bad), 4).is_err());
    }
    Ok(())
}
#[test]
fn named_and_unknown_references_are_not_fabricated() -> std::io::Result<()> {
    let mut data = fixture();
    data[0x184..0x186].copy_from_slice(&1u16.to_le_bytes());
    data[0x188..0x18c].copy_from_slice(&23u32.to_le_bytes());
    data[0x18c..0x190].copy_from_slice(&47u32.to_le_bytes());
    assert!(matches!(
        entries(&data, &segment(&data), 1)?[0].image,
        ImageReference::Named([23, 47])
    ));
    data[0x184..0x186].copy_from_slice(&5u16.to_le_bytes());
    assert!(matches!(
        entries(&data, &segment(&data), 1)?[0].image,
        ImageReference::Unsupported { kind: 5, .. }
    ));
    Ok(())
}
