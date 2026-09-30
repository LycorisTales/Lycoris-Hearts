#[test]
fn p12_palette_gpu_upload_tracks_changed_bytes_not_float_parameters() -> io::Result<()> {
    use lycoris_formats::{
        chain,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let Some((device, queue)) = test_device() else {
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"1209#0.7/1~0".parse().map_err(io::Error::other)?)?;
    let segments = chain::segments(&bytes, 65536)?;
    let (segment_index, segment) = segments
        .iter()
        .enumerate()
        .find(|(_, s)| s.magic == *b"FPS\0")
        .ok_or_else(|| io::Error::other("Ridley FPS absent"))?;
    let records = palette_morph::records(segment, 4096)?;
    let blush = records
        .iter()
        .find(|r| r.word_08 == 1 && r.slot == 1)
        .ok_or_else(|| io::Error::other("Ridley blush absent"))?;
    let entries = texture::entries(&bytes, segment, 65536)?;
    let values = [0.0, 1.0e-12, 1.0];
    let stored = vec![0u8; 1024];
    let mut cluts = Vec::new();
    for value in values {
        let row = [palette_morph::RecordLiveValue::new(blush.offset, value)];
        cluts.push(
            palette_morph::effective_clut_with_record_values(
                segment.payload(),
                &records,
                blush.slot,
                &stored,
                palette_morph::Limits::default(),
                &palette_morph::LiveParameters::default(),
                &row,
            )?
            .0,
        );
    }
    assert_eq!(
        cluts[0], cluts[1],
        "fixture must keep actual CLUT bytes unchanged"
    );
    assert_ne!(
        cluts[0], cluts[2],
        "fixture must cross CLUT byte quantization"
    );
    let authored_clut = palette_morph::effective_clut_with_record_values(
        segment.payload(),
        &records,
        blush.slot,
        &stored,
        palette_morph::Limits::default(),
        &palette_morph::LiveParameters::default(),
        &[],
    )?
    .0;
    assert_eq!(
        authored_clut, cluts[0],
        "authored base and zero write must have equal CLUT bytes"
    );
    for animated in [false, true] {
        let mut library = MaterialLibrary::new(&device, &queue, 16 * 1024 * 1024)?;
        let owner = library.register_package("1209#0.7/1~0", &bytes)?;
        let animation = lycoris_render::map_material::AnimatedBinding {
            texture: None,
            scrolls: Vec::new(),
        };
        let mut results = Vec::new();
        let base_request = SlotRequest {
            package: owner,
            segment_index,
            segment,
            entries: &entries,
            slot: 0,
            reference: [blush.slot as u32, 1],
            address: address_mode(segment),
            palette_morph: palette_morph::LiveParameters::default(),
            palette_records: &[],
        };
        let base_bind = if animated {
            library.resolve_animated(
                &device,
                &queue,
                &bytes,
                base_request,
                None,
                17,
                Some(&animation),
            )?
        } else {
            library.resolve(&device, &queue, &bytes, base_request)?
        };
        let base_uploaded = library.uploaded_texels();
        for value in values {
            let row = [palette_morph::RecordLiveValue::new(blush.offset, value)];
            let request = SlotRequest {
                package: owner,
                segment_index,
                segment,
                entries: &entries,
                slot: 0,
                reference: [blush.slot as u32, 1],
                address: address_mode(segment),
                palette_morph: palette_morph::LiveParameters::default(),
                palette_records: &row,
            };
            let bind = if animated {
                library.resolve_animated(
                    &device,
                    &queue,
                    &bytes,
                    request,
                    None,
                    17,
                    Some(&animation),
                )?
            } else {
                library.resolve(&device, &queue, &bytes, request)?
            };
            assert_ne!(bind, 0, "fixture must resolve a textured GPU binding");
            results.push((bind, library.uploaded_texels()));
        }
        assert_eq!(
            results[0],
            (base_bind, base_uploaded),
            "animated={animated}: authored base to zero must reuse bytes"
        );
        assert_eq!(
            results[0], results[1],
            "animated={animated}: float-only change must not upload or replace binding"
        );
        assert!(
            results[2].1 > results[1].1,
            "animated={animated}: changed pixels must upload"
        );
        println!("P12 Ridley CLUT animated={animated}: bind/upload counts {results:?}");
    }
    Ok(())
}
