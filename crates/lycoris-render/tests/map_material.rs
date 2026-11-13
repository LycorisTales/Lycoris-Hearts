use lycoris_assets::material_animation::ScrollAnimation;
use lycoris_formats::{
    fis::{AlphaScale, RgbaImage},
    texture_order::ScrollRecord,
};
use lycoris_render::map_material;
use std::io;

fn scroll(mode: u8) -> ScrollAnimation {
    ScrollAnimation::new(
        ScrollRecord {
            index: 0,
            offset: 0,
            slot: 0,
            window: [0, 0, 4, 2],
            far: [0, 0],
            mode,
            id: 99,
            rate_bits: 0,
        },
        1,
    )
}

#[test]
fn set_tag_four_rectangles_roll_pristine_pixels_and_preserve_alpha() -> io::Result<()> {
    let mut animation = scroll(0);
    animation.write_counter(0, 1);
    animation.write_counter(7, -1);
    let mut image = RgbaImage {
        dimensions: [4, 2],
        alpha: AlphaScale::GsStored,
        pixels: (0..8).map(|i| [i, 0, 0, 19 + i]).collect(),
    };
    map_material::scroll_image(&mut image, &animation)?;
    assert_eq!(
        image.pixels.iter().map(|p| p[0]).collect::<Vec<_>>(),
        [5, 6, 7, 4, 1, 2, 3, 0]
    );
    assert_eq!(image.pixels[0][3], 24);
    Ok(())
}

#[test]
fn order_binding_uses_texture_name_and_redirects_whole_fis_payload() -> io::Result<()> {
    use lycoris_formats::{
        chain::Segment,
        texture::{Entry, ImageReference},
    };
    use lycoris_render::pose::TextureWrite;
    let mut bytes = vec![0u8; 0x300];
    for (at, word) in [
        (0x58, 0x80u32),
        (0x90, 1),
        (0x9c, 7),
        (0xa0, 999),
        (0x10c, 0x80),
        (0x114, 0x1234),
        (0x118, 0x5678),
        (0x194, 4),
        (0x198, 0x10),
        (0x19c, 2),
        (0x1a0, 0x110),
        (0x1a4, 2),
    ] {
        bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes[0x100..0x104].copy_from_slice(b"FIS\0");
    bytes[0x180..0x184].copy_from_slice(b"FISA");
    bytes[0x190..0x192].copy_from_slice(&2u16.to_le_bytes());
    let segment = Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    let entries = [Entry {
        package_offset: 0xd0,
        id: 7,
        kind: 0,
        raw: &bytes[0xd0..0x100],
        image: ImageReference::ClutHeader {
            package_offset: 0x110,
        },
    }];
    let mut write = TextureWrite {
        node: 3,
        name: [0x1234, 0x5678],
        type_id: 33,
        axis: 0,
        value: 2.0,
    };
    let selected = map_material::binding(&bytes, &segment, &entries, 3, 7, &[write])?
        .ok_or_else(|| io::Error::other("order not bound"))?;
    assert_eq!(selected.texture, Some(0x210));
    let retained = map_material::binding_live(
        &bytes,
        &segment,
        &entries,
        7,
        &[map_material::LiveTextureRecord {
            offset: 0x84,
            value: map_material::LiveTextureValue::Order(2),
        }],
    )?
    .ok_or_else(|| io::Error::other("retained order not bound"))?;
    assert_eq!(retained.texture, Some(0x210));
    assert!(
        map_material::binding_live(
            &bytes,
            &segment,
            &entries,
            7,
            &[map_material::LiveTextureRecord {
                offset: 0x85,
                value: map_material::LiveTextureValue::Order(2),
            }],
        )
        .is_err(),
        "a nearby attachment cannot silently bind"
    );
    write.type_id = 36;
    write.value = 1.9;
    assert_eq!(
        map_material::binding(&bytes, &segment, &entries, 3, 7, &[write])?
            .and_then(|binding| binding.texture),
        Some(0x110)
    );
    write.name = [999, 0];
    assert!(map_material::binding(&bytes, &segment, &entries, 3, 7, &[write])?.is_none());
    Ok(())
}

#[test]
fn retained_scrolls_keep_duplicate_attachment_identity_and_camera_mode() -> io::Result<()> {
    use lycoris_formats::chain::Segment;
    let mut bytes = vec![0u8; 0x200];
    let mut put = |at: usize, word: u32| {
        bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
    };
    // SPF payload pointer +0x44 -> count+two 48-byte records. Both own slot 7;
    // only the second attachment receives the retained controller value.
    put(0x54, 0x80);
    put(0x90, 2);
    put(0x9c, 7);
    put(0xcc, 7);
    let segment = Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    let row = map_material::LiveTextureRecord {
        offset: 0xb4,
        value: map_material::LiveTextureValue::Scroll([3, -4]),
    };
    let binding = map_material::binding_live(&bytes, &segment, &[], 7, &[row])?
        .ok_or_else(|| io::Error::other("retained scroll not bound"))?;
    assert_eq!(binding.scrolls.len(), 1);
    assert_eq!(binding.scrolls[0].index, 2);
    assert_eq!(binding.scrolls[0].offset, [3, -4]);
    // A mode-2 attachment still binds with its retained counters. The draw
    // camera updates those counters immediately before the texels are copied.
    let mut camera_bytes = bytes.clone();
    camera_bytes[0xe8..0xec].copy_from_slice(&2u32.to_le_bytes());
    let camera_segment = Segment {
        data: &camera_bytes,
        ..segment
    };
    let camera = map_material::binding_live(&camera_bytes, &camera_segment, &[], 7, &[row])?
        .ok_or_else(|| io::Error::other("camera scroll not bound"))?;
    assert_eq!(camera.scrolls[0].record.mode, 2);
    assert_eq!(camera.scrolls[0].offset, [3, -4]);
    Ok(())
}

#[test]
fn direct_palette_binding_uses_name_variant_first_attachment_and_last_write() -> io::Result<()> {
    use lycoris_formats::{
        chain::Segment,
        texture::{Entry, ImageReference},
    };
    use lycoris_render::pose::PaletteWrite;
    let mut bytes = vec![0u8; 0x300];
    bytes[..4].copy_from_slice(b"FPS\0");
    let word = |bytes: &mut [u8], at: usize, value: u32| {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    // Offsets below are payload-relative, so add the 16-byte segment header.
    word(&mut bytes, 0x10 + 0x4c, 0x80);
    word(&mut bytes, 0x10 + 0x80, 2);
    for (index, at) in [0x94usize, 0xb4].into_iter().enumerate() {
        word(&mut bytes, at + 8, index as u32);
        word(&mut bytes, at + 0x0c, 0.1f32.to_bits());
        bytes[at + 0x10..at + 0x12].copy_from_slice(&7u16.to_le_bytes());
        bytes[at + 0x12..at + 0x14].copy_from_slice(&1u16.to_le_bytes());
        bytes[at + 0x14..at + 0x16].copy_from_slice(&1u16.to_le_bytes());
        bytes[at + 0x16..at + 0x18].copy_from_slice(&3u16.to_le_bytes());
        word(&mut bytes, at + 0x18, 0x100);
        word(&mut bytes, at + 0x1c, 0x20);
    }
    let segment = Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    let entries = [Entry {
        package_offset: 0,
        id: 7,
        kind: 1,
        raw: &[],
        image: ImageReference::Named([12, 34]),
    }];
    let mut write = PaletteWrite {
        track: 0,
        channel: 0,
        node: 5,
        name: [12, 34],
        variant: 3,
        value: 0.25,
    };
    assert!(map_material::palette_records(&bytes, &segment, &entries, 6, &[write])?.is_empty());
    write.name[0] = 13;
    assert!(map_material::palette_records(&bytes, &segment, &entries, 5, &[write])?.is_empty());
    write.name[0] = 12;
    write.variant = 4;
    assert!(map_material::palette_records(&bytes, &segment, &entries, 5, &[write])?.is_empty());
    write.variant = 3;
    let mut later = write;
    later.value = 0.0;
    let resolved = map_material::palette_records(&bytes, &segment, &entries, 5, &[write, later])?;
    assert_eq!(resolved.len(), 1, "first attached matching record wins");
    assert_eq!(resolved[0].offset, 0x84);
    assert_eq!(resolved[0].value(), 0.0, "explicit later zero must persist");
    Ok(())
}
