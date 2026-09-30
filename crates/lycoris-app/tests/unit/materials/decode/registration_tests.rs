use super::*;

#[test]
#[ignore = "requires GPU; prepared material registration, errors and live budget"]
fn prepared_material_gpu_registrations_errors_and_refunds() -> Result<(), Box<dyn std::error::Error>>
{
    use super::super::{AddressMode, MaterialLibrary, SlotRequest};
    use egui_wgpu::wgpu;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let bytes = Arc::new(tests::fixture());
    let cache = PreparedMaterials::prepare(
        PreparedMaterialSource::Entity(Arc::clone(&bytes)),
        PredecodeLimits::default(),
        || false,
    )?;
    let segments = chain::segments(&bytes, 2)?;
    let entries = texture::entries(&bytes, &segments[0], 65536)?;
    let request = |owner| SlotRequest {
        package: owner,
        segment_index: 0,
        segment: &segments[0],
        entries: &entries,
        slot: 0,
        reference: [7, 0],
        address: AddressMode::Repeat,
        palette_morph: palette_morph::LiveParameters::default(),
        palette_records: &[],
    };
    let mut library = MaterialLibrary::new(&device, &queue, 2)?;
    let first = library.register_package_prepared("same", &bytes, Some(&cache))?;
    let second = library.register_package_prepared("same", &bytes, Some(&cache))?;
    assert_ne!(first, second);
    let a = library.resolve_prepared(&device, &queue, &bytes, request(first), Some(&cache))?;
    let b = library.resolve_prepared(&device, &queue, &bytes, request(second), Some(&cache))?;
    assert_ne!(a, b);
    assert_eq!(library.remaining_pixels, 0);
    let staged = library.clone();
    library.retain_packages(&BTreeSet::new());
    assert_eq!(library.remaining_pixels, 2);
    assert!(staged.bind(a).is_some());
    assert!(
        library
            .register_package_prepared("same", &bytes.as_ref().clone(), Some(&cache))
            .is_err()
    );
    // Both a successful predecode and a malformed indexed transfer must retain
    // the ordinary decoder's exact error ordering under an exhausted live budget.
    let mut malformed = tests::fixture();
    malformed.resize(0xb00, 0);
    malformed[0x410..0x412].copy_from_slice(&0x2000u16.to_le_bytes());
    malformed[0x412..0x414].copy_from_slice(&256u16.to_le_bytes());
    for (at, word) in [
        (0x404, 0x6f0u32),
        (0x41c, 0x4f0),
        (0x420, 0x400),
        (0x424, 0x40),
        (0x904, 4),
        (0x908, 0x570),
    ] {
        malformed[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    malformed[0x900..0x904].copy_from_slice(&[1, 0, 1, 0]);
    malformed[0x90c..0x90e].copy_from_slice(&0x13u16.to_le_bytes());
    for pixel in malformed[0x500..0x900].as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&[1, 2, 3, 128]);
    }
    let packet = &mut malformed[0x450..0x4d0];
    packet[16..24].copy_from_slice(&(4u64 | (1u64 << 60)).to_le_bytes());
    packet[24..32].copy_from_slice(&14u64.to_le_bytes());
    for (index, value) in [0, 0, 16 | (16u64 << 32), 0].into_iter().enumerate() {
        let at = 32 + index * 16;
        packet[at..at + 8].copy_from_slice(&value.to_le_bytes());
        packet[at + 8..at + 16].copy_from_slice(&(0x50u64 + index as u64).to_le_bytes());
    }
    packet[108..112].copy_from_slice(&0x50000041u32.to_le_bytes());
    packet[112..120].copy_from_slice(&(64u64 | (2u64 << 58)).to_le_bytes());

    assert_eq!(
        fis::parse(&malformed, 0x400, MAX_IMAGE_BYTES)?
            .palettes_from_upload(&malformed, 16)?
            .len(),
        1
    );
    let mut missing = tests::fixture();
    missing[0x138..0x13c].copy_from_slice(&999u32.to_le_bytes());
    for (bytes, reference, limit, indexed_transfer) in [
        (bytes, [7, 0], 0, false),
        (Arc::new(malformed), [7, 0], 0, true),
        (Arc::new(missing), [999, 0], 2, false),
    ] {
        let cache = PreparedMaterials::prepare(
            PreparedMaterialSource::Entity(Arc::clone(&bytes)),
            PredecodeLimits::default(),
            || false,
        )?;
        let segments = chain::segments(&bytes, 2)?;
        let entries = texture::entries(&bytes, &segments[0], 65536)?;
        let request = |owner| SlotRequest {
            package: owner,
            segment_index: 0,
            segment: &segments[0],
            entries: &entries,
            slot: 0,
            reference,
            address: AddressMode::Repeat,
            palette_morph: palette_morph::LiveParameters::default(),
            palette_records: &[],
        };
        let mut warm = MaterialLibrary::new(&device, &queue, limit)?;
        let mut cold = MaterialLibrary::new(&device, &queue, limit)?;
        let warm_id = warm.register_package_prepared("bad", &bytes, Some(&cache))?;
        let cold_id = cold.register_package("bad", &bytes)?;
        assert!(
            warm.unresolved().is_empty(),
            "preparation/registration report no unused effects"
        );
        assert_eq!(
            warm.resolve_prepared(&device, &queue, &bytes, request(warm_id), Some(&cache))?,
            0
        );
        assert_eq!(cold.resolve(&device, &queue, &bytes, request(cold_id))?, 0);
        assert_eq!(warm.unresolved()[0].reason, cold.unresolved()[0].reason);
        if indexed_transfer {
            assert!(matches!(
                cache.get(0, reference),
                Some(PreparedImage::Unresolved(_))
            ));
            assert!(warm.unresolved()[0].reason.contains("pixel budget"));
        }
    }
    Ok(())
}
