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
        assert_eq!(*image.pixels, [[1, 2, 3, 201]]);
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
            mip_chains: false,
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

fn gradient(side: u8) -> Vec<[u8; 4]> {
    (0..side * side)
        .map(|i| [i, i.wrapping_mul(3), 255 - i, i / 2])
        .collect()
}

fn with_images(images: &[[u32; 2]], pixels: &[[u8; 4]]) -> PreparedMaterials {
    let mut cache = PreparedMaterials::empty(PreparedMaterialSource::Entity(Arc::new(fixture())));
    for &material in images {
        cache.entries.push((
            Reference {
                segment: 0,
                material,
            },
            PreparedImage::Decoded(PreparedTexture::new(fis::RgbaImage {
                dimensions: [8, 8],
                pixels: pixels.to_vec(),
                alpha: fis::AlphaScale::GsStored,
            })),
        ));
    }
    cache
}

fn chain_of(cache: &PreparedMaterials, material: [u32; 2]) -> Option<Vec<MipLevel>> {
    match cache.get(0, material) {
        Some(PreparedImage::Decoded(texture)) => texture.mips.clone(),
        _ => None,
    }
}

#[test]
fn prepared_mip_chains_equal_the_upload_chain_and_only_fill_free_bytes() -> io::Result<()> {
    let pixels = gradient(8);
    let mut cache = with_images(&[[1, 0], [2, 0]], &pixels);
    let images = cache.retained_bytes();
    let one_chain = mip_chain_bytes([8, 8]);
    cache.attach_mip_chains(images + one_chain, &mut || false)?;
    assert_eq!(
        chain_of(&cache, [1, 0]),
        Some(box_mip_chain([8, 8], &pixels)?)
    );
    assert_eq!(chain_of(&cache, [2, 0]), None);
    assert_eq!(cache.stats().mip_chains, 1);
    assert!(cache.retained_bytes() <= images + one_chain);
    Ok(())
}

#[test]
fn editing_an_image_rebuilds_its_prepared_chain() -> io::Result<()> {
    let pixels = gradient(8);
    let mut cache = with_images(&[[1, 0], [2, 0]], &pixels);
    let images = cache.retained_bytes();
    cache.attach_mip_chains(images + mip_chain_bytes([8, 8]), &mut || false)?;
    cache.edit_images(|_, _, image| image.pixels[0] = [255, 0, 0, 128]);
    let mut edited = pixels.clone();
    edited[0] = [255, 0, 0, 128];
    let Some(PreparedImage::Decoded(texture)) = cache.get(0, [1, 0]) else {
        return Err(io::Error::other("edited image not prepared"));
    };
    assert_eq!(*texture.pixels, edited);
    assert_eq!(texture.mips, Some(box_mip_chain([8, 8], &edited)?));
    assert_eq!(chain_of(&cache, [2, 0]), None);
    Ok(())
}

#[test]
fn the_fixture_prepares_mip_chains_only_when_asked() -> io::Result<()> {
    let source = PreparedMaterialSource::Entity(Arc::new(fixture()));
    let plain = PreparedMaterials::prepare(source.clone(), PredecodeLimits::default(), || false)?;
    assert_eq!(chain_of(&plain, [7, 0]), None);
    let limits = PredecodeLimits {
        mip_chains: true,
        ..Default::default()
    };
    let chained = PreparedMaterials::prepare(source, limits, || false)?;
    // A 1x1 image has no level below level 0.
    assert_eq!(chain_of(&chained, [7, 0]), Some(Vec::new()));
    assert_eq!(
        (plain.stats().mip_chains, chained.stats().mip_chains),
        (0, 2)
    );
    assert_eq!(
        PredecodeStats {
            mip_chains: 0,
            ..chained.stats()
        },
        plain.stats()
    );
    Ok(())
}

#[test]
fn upscaled_pictures_take_images_places_only_while_the_allowance_lasts() -> io::Result<()> {
    let pixels = gradient(8);
    let big: Vec<[u8; 4]> = (0..32 * 32).map(|at| [at as u8, 9, 9, 128]).collect();
    let folder = std::env::temp_dir().join(format!("lycoris-allowance-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    write_cache_file(&folder.join(cache_name([8, 8], &pixels)), [32, 32], &big)?;
    // What one 4x picture of an 8x8 image adds at most: itself and its
    // chain, twice, and the chain's records.
    let one = (8usize * 8 * 16 * 4 * 8).div_ceil(3) + 512;
    let mut none = with_images(&[[1, 0], [2, 0]], &pixels);
    let mut first = with_images(&[[1, 0], [2, 0]], &pixels);
    let mut both = with_images(&[[1, 0], [2, 0]], &pixels);
    let native = none.retained_bytes();
    let replaced = [
        none.replace_from(&folder, one - 1),
        first.replace_from(&folder, one),
        both.replace_from(&folder, 2 * one),
    ];
    std::fs::remove_dir_all(&folder)?;
    // Replaced, and left out for want of room.
    assert_eq!(replaced, [(0, 2), (1, 1), (2, 0)]);
    // The image past the allowance is left as the disc has it.
    let Some(PreparedImage::Decoded(left)) = first.get(0, [2, 0]) else {
        return Err(io::Error::other("the second image is not prepared"));
    };
    assert_eq!((left.dimensions, left.native().is_none()), ([8, 8], true));
    let Some(PreparedImage::Decoded(texture)) = first.get(0, [1, 0]) else {
        return Err(io::Error::other("the first image is not prepared"));
    };
    assert_eq!(texture.dimensions, [32, 32]);
    assert_eq!(*texture.pixels, big);
    assert_eq!(texture.mips, Some(box_mip_chain([32, 32], &big)?));
    // The image it stands for is still there, at its own size.
    assert_eq!(
        texture
            .native()
            .map(|(size, original)| (size, original.to_vec())),
        Some(([8, 8], pixels.clone()))
    );
    // The disc's own images are counted as before; the pictures beside them.
    for cache in [&none, &first, &both] {
        assert_eq!(cache.native_bytes(), native);
        assert_eq!(cache.pixels(), none.pixels());
    }
    assert_eq!(none.upscaled_bytes(), 0);
    assert!(first.upscaled_bytes() > 0 && first.upscaled_bytes() <= one);
    assert!(both.upscaled_bytes() <= 2 * one);
    Ok(())
}
