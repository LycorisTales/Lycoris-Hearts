use super::*;

pub(super) fn fixture() -> Vec<u8> {
    let mut bytes = vec![0u8; 0x500];
    bytes[..4].copy_from_slice(b"FPS\0");
    for (at, word) in [
        (4, 0x3f0u32),
        (12, 0x400),
        (0x18, 0x2f0),
        (0x44, 2),
        (0x50, 1),
    ] {
        bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes[0x74..0x76].copy_from_slice(&0x140u16.to_le_bytes());
    bytes[0x84..0x86].copy_from_slice(&9u16.to_le_bytes());
    bytes[0x1b4..0x1b6].copy_from_slice(&0x40u16.to_le_bytes());
    bytes[0x1c4..0x1c6].copy_from_slice(&8u16.to_le_bytes());
    let textured_tag = (1u64 << 46) | (16u64 << 47);
    bytes[0x110..0x118].copy_from_slice(&textured_tag.to_le_bytes());
    bytes[0x170..0x178].copy_from_slice(&textured_tag.to_le_bytes());
    for (at, word) in [(0x134, 1u32), (0x138, 7), (0x198, 7), (0x19c, 1)] {
        bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes[0x304..0x306].copy_from_slice(&4u16.to_le_bytes());
    bytes[0x306..0x308].copy_from_slice(&7u16.to_le_bytes());
    bytes[0x328..0x32c].copy_from_slice(&0x110u32.to_le_bytes());
    bytes[0x400..0x404].copy_from_slice(b"FIS\0");
    for (at, word) in [(0x404, 0xf0u32), (0x41c, 0x20), (0x434, 4), (0x438, 0x30)] {
        bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes[0x430..0x434].copy_from_slice(&[1, 0, 1, 0]);
    bytes[0x4c0..0x4c4].copy_from_slice(&[1, 2, 3, 201]);
    bytes
}

#[test]
fn source_is_pinned_and_other_allocations_never_match() -> io::Result<()> {
    let source = Arc::new(fixture());
    let weak = Arc::downgrade(&source);
    let copy = source.as_ref().clone();
    let cache = PreparedMaterials::prepare(
        PreparedMaterialSource::Entity(source),
        PredecodeLimits::default(),
        || false,
    )?;
    assert!(weak.upgrade().is_some());
    assert!(!cache.matches(&copy));
    assert_eq!(cache.digest(), super::super::content_digest(&copy));
    assert_eq!(cache.stats().decoded, 2);
    for material in [[7, 0], [7, 1]] {
        let Some(PreparedImage::Decoded(image)) = cache.get(0, material) else {
            return Err(io::Error::other("fixture image not prepared"));
        };
        assert_eq!(image.pixels, [[1, 2, 3, 201]]);
        assert_eq!(image.alpha, fis::AlphaScale::GsStored);
    }
    drop(cache);
    assert!(weak.upgrade().is_none());
    Ok(())
}

#[test]
fn pixel_and_byte_limits_defer_without_creating_material_errors() -> io::Result<()> {
    let source = PreparedMaterialSource::Entity(Arc::new(fixture()));
    let limits = PredecodeLimits {
        max_pixels: 1,
        ..Default::default()
    };
    let cache = PreparedMaterials::prepare(source.clone(), limits, || false)?;
    assert_eq!(
        (
            cache.stats().decoded,
            cache.stats().deferred,
            cache.stats().unresolved
        ),
        (1, 1, 0)
    );
    assert!(cache.retained_bytes() <= limits.max_bytes);
    let limits = PredecodeLimits {
        max_bytes: PreparedMaterials::empty_retained_bytes(),
        ..Default::default()
    };
    let cache = PreparedMaterials::prepare(source.clone(), limits, || false)?;
    assert_eq!(
        (
            cache.stats().decoded,
            cache.stats().deferred,
            cache.stats().unresolved
        ),
        (0, 2, 0)
    );
    assert_eq!(cache.retained_bytes(), limits.max_bytes);
    let empty = PreparedMaterials::prepare(
        source,
        PredecodeLimits {
            max_bytes: 0,
            max_pixels: 0,
            max_references: 0,
        },
        || false,
    )?;
    assert_eq!(empty.pixels(), 0);
    Ok(())
}

#[test]
fn unresolved_reference_keeps_ordinary_reason_and_cancellation_returns_no_cache() -> io::Result<()>
{
    let mut bytes = fixture();
    bytes[0x138..0x13c].copy_from_slice(&999u32.to_le_bytes());
    let source = PreparedMaterialSource::Entity(Arc::new(bytes));
    let cache = PreparedMaterials::prepare(source.clone(), PredecodeLimits::default(), || false)?;
    let segments = chain::segments(source.bytes(), 2)?;
    let entries = texture::entries(source.bytes(), &segments[0], 65536)?;
    let cold = decode_image(
        source.bytes(),
        &segments[0],
        &entries,
        [999, 0],
        16,
        &mut BTreeMap::new(),
        0usize,
        &palette_morph::LiveParameters::default(),
        &[],
        None,
    )
    .err();
    let Some(PreparedImage::Unresolved(reason)) = cache.get(0, [999, 0]) else {
        return Err(io::Error::other("missing unresolved reference"));
    };
    assert_eq!(Some(reason), cold.as_ref());
    let mut checks = 0;
    let cancelled = PreparedMaterials::prepare(source, PredecodeLimits::default(), || {
        checks += 1;
        checks == 5
    })
    .err();
    assert_eq!(
        cancelled.map(|error| error.kind()),
        Some(io::ErrorKind::Interrupted)
    );
    Ok(())
}
