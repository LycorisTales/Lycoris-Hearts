use super::*;

/// CSsfHandler::CreateTree USA 23D180..23D24C and its second pass
/// 23EFE8..23F0F4: each parameter byte lands in its CProjector field, and a
/// texture reference of kind 1 names a global texture while any other kind
/// embeds the CTpfcFile 0x30 bytes into the reference.
#[test]
fn a_projector_parameter_block_reads_every_createtree_field() {
    let mut payload = vec![0u8; 0x80];
    payload[0..4].copy_from_slice(&3u32.to_le_bytes());
    payload[4..8].copy_from_slice(&4u32.to_le_bytes());
    payload[8..12].copy_from_slice(&5u32.to_le_bytes());
    payload[0x0c..0x10].copy_from_slice(&0x40u32.to_le_bytes());
    payload[0x10..0x14].copy_from_slice(&256.0f32.to_le_bytes());
    payload[0x14..0x18].copy_from_slice(&96.0f32.to_le_bytes());
    payload[0x18..0x1c].copy_from_slice(&0.25f32.to_le_bytes());
    payload[0x1c..0x20].copy_from_slice(&(-0.25f32).to_le_bytes());
    payload[0x20..0x24].copy_from_slice(&0x0000_0006u32.to_le_bytes());
    payload[0x24] = 7;
    payload[0x26] = 2;
    payload[0x27] = 9;
    payload[0x28] = 1;
    payload[0x29] = 0;
    payload[0x2b] = 1;
    payload[0x2c] = 0;
    payload[0x2d] = 1;
    payload[0x2e] = 0;
    // Reference kind 1 at +0x40: SearchTextureGlobal(+0x48, +0x4C).
    payload[0x44..0x46].copy_from_slice(&1u16.to_le_bytes());
    payload[0x48..0x4c].copy_from_slice(&0x1111_2222u32.to_le_bytes());
    payload[0x4c..0x50].copy_from_slice(&0x3333_4444u32.to_le_bytes());

    let record = ProjectorRecord::parse(&payload, 0x1000).unwrap();
    assert_eq!(record.target_node, 3);
    assert_eq!(record.light_node, 4);
    assert_eq!(record.camera_node, 5);
    assert_eq!(record.distance_218, 256.0);
    assert_eq!(record.intensity_21c, 96.0);
    assert_eq!(record.centre_raw, [0.25, -0.25]);
    assert_eq!(record.mask_22c, 6);
    assert_eq!(record.clut_offset_2c1, 7);
    assert_eq!(record.blend_2be, 2);
    assert!(record.auto_texture_animation);
    assert!(record.look_at_2bc);
    assert!(!record.parallel_2c5);
    assert!(record.sync_light_2c3);
    assert!(!record.sync_camera_2c4);
    assert!(record.repeat_2c6);
    assert!(!record.two_sided_2c7);
    assert_eq!(
        record.texture,
        ProjectorTextureSource::Named([0x1111_2222, 0x3333_4444])
    );

    // Any other kind: the embedded file at reference + 0x30.
    payload[0x44..0x46].copy_from_slice(&0u16.to_le_bytes());
    let record = ProjectorRecord::parse(&payload, 0x1000).unwrap();
    assert_eq!(
        record.texture,
        ProjectorTextureSource::Embedded {
            package_offset: 0x1000 + 0x40 + 0x30
        }
    );

    // 23F08C: +0x2A non-zero takes the multipass texture and attaches none.
    payload[0x2a] = 2;
    let record = ProjectorRecord::parse(&payload, 0x1000).unwrap();
    assert_eq!(
        record.texture,
        ProjectorTextureSource::Multipass { one_based_index: 2 }
    );

    // 23F084: a zero +0x0C offset skips the texture, +0x2A included.
    payload[0x0c..0x10].copy_from_slice(&0u32.to_le_bytes());
    let record = ProjectorRecord::parse(&payload, 0x1000).unwrap();
    assert_eq!(record.texture, ProjectorTextureSource::None);
}

/// MakeProjectionMatrix USA 217C70..217C98 reads the log2 width and height
/// from `+0x0E`/`+0x0F` of the header the TPFC `+0x10`'s `+0x0C` points at.
#[test]
fn a_tpfc_file_gives_its_log2_texture_size() {
    let mut package = vec![0u8; 0x80];
    package[0x20 + 0x10 + 0x0c..0x20 + 0x10 + 0x10].copy_from_slice(&0x20u32.to_le_bytes());
    package[0x20 + 0x10 + 0x20 + 0x0e] = 7;
    package[0x20 + 0x10 + 0x20 + 0x0f] = 6;
    assert_eq!(tpfc_size_log2(&package, 0x20).unwrap(), [7, 6]);
}

/// CTextureOrderAnimation::InitializeDirect USA 26A4E0 walks the TPFC chain
/// to its FISA segment; SetTexture 26A3E0 picks the entry by subtracting
/// durations from `frame mod total`, running odd cycles backwards in mode 1
/// and holding the ends in mode 2.
#[test]
fn a_projector_flip_book_selects_its_frame_like_settexture() {
    let mut package = vec![0u8; 0x60];
    // TPFC at 0: a first segment whose +0x0C link reaches FISA at 0x20.
    package[0x0c..0x10].copy_from_slice(&0x20u32.to_le_bytes());
    package[0x20..0x24].copy_from_slice(b"FISA");
    package[0x30..0x32].copy_from_slice(&2u16.to_le_bytes());
    package[0x32..0x34].copy_from_slice(&1u16.to_le_bytes());
    package[0x34..0x38].copy_from_slice(&5u32.to_le_bytes());
    package[0x38..0x3c].copy_from_slice(&0x100u32.to_le_bytes());
    package[0x3c..0x40].copy_from_slice(&2u32.to_le_bytes());
    package[0x40..0x44].copy_from_slice(&0x200u32.to_le_bytes());
    package[0x44..0x48].copy_from_slice(&3u32.to_le_bytes());
    let order = tpfc_fisa_order(&package, 0).unwrap().unwrap();
    assert_eq!(order.frames, vec![(0x100, 2), (0x200, 3)]);
    assert_eq!(order.frame_index(1), Some(0));
    assert_eq!(order.frame_index(2), Some(1));
    // Mode 1, second cycle: 6 -> remainder 1 -> 5 - 1 - 1 = 3 -> entry 1.
    assert_eq!(order.frame_index(6), Some(1));
    let clamp = FisaOrder {
        mode: 2,
        ..order.clone()
    };
    assert_eq!(clamp.frame_index(12), Some(1));
    let wrap = FisaOrder { mode: 0, ..order };
    assert_eq!(wrap.frame_index(5), Some(0));
}
