use super::*;
use crate::{font_glyphs::font_page_atlas_scaled, overlay::TextureKey};
use lycoris_formats::font::{CLUT_ENTRIES, Limits, TileOrigin};
use std::{io, sync::Arc};

fn fixture() -> io::Result<(TilePage, Clut)> {
    let bytes: Vec<_> = (0..4 * TILE_BYTES)
        .map(|index| (index % 251) as u8)
        .collect();
    let tiles = TilePage::new(1, 0, TileOrigin::FontMember(2), &bytes, &Limits::default())?;
    let words = std::array::from_fn(|index| 0x8000_0000 | index as u32 * 0x0003_0201);
    Ok((tiles, Clut::from_words(words)))
}

fn request(first: usize) -> AtlasRequest {
    AtlasRequest {
        bank: 1,
        first,
        count: 1,
        columns: 1,
        key: TextureKey { id: 1, revision: 1 },
        cell_scale: [1, 1],
        format: CellFormat::SignedDistance,
    }
}

fn publish(
    cache: &mut AtlasCache,
    tiles: &TilePage,
    clut: &Clut,
    request: &AtlasRequest,
) -> io::Result<OverlayImage> {
    let (image, sources) = font_page_atlas_scaled(tiles, clut, request, None)?;
    cache.insert(tiles, clut, request, &image, &sources);
    Ok(image)
}

#[test]
fn retained_atlas_preserves_pixels_sdf_sources_and_new_publication_keys() -> io::Result<()> {
    let (tiles, clut) = fixture()?;
    let mut cache = AtlasCache::default();
    let original = AtlasRequest {
        count: 4,
        columns: 2,
        cell_scale: [2, 4],
        ..request(0)
    };
    let (reference, sources) = font_page_atlas_scaled(&tiles, &clut, &original, None)?;
    cache.insert(&tiles, &clut, &original, &reference, &sources);
    let retained = cache
        .get(&tiles, &clut, &original)
        .ok_or_else(|| io::Error::other("atlas not retained"))?;
    assert_eq!(retained, (reference.clone(), sources.clone()));
    assert!(Arc::ptr_eq(&reference.pixels, &retained.0.pixels));
    let changed = AtlasRequest {
        key: TextureKey {
            id: 0x1234,
            revision: 99,
        },
        ..original
    };
    let (expected, expected_sources) = font_page_atlas_scaled(&tiles, &clut, &changed, None)?;
    let new_publication = cache
        .get(&tiles, &clut, &changed)
        .ok_or_else(|| io::Error::other("equivalent atlas missed"))?;
    assert_eq!(new_publication, (expected, expected_sources));
    assert!(Arc::ptr_eq(&reference.pixels, &new_publication.0.pixels));
    Ok(())
}

#[test]
fn atlas_reuse_checks_exact_source_palette_and_request_geometry() -> io::Result<()> {
    let (tiles, clut) = fixture()?;
    let mut cache = AtlasCache::default();
    let original = request(0);
    publish(&mut cache, &tiles, &clut, &original)?;
    for changed in [
        AtlasRequest {
            bank: 2,
            ..original
        },
        AtlasRequest {
            first: 1,
            ..original
        },
        AtlasRequest {
            count: 2,
            ..original
        },
        AtlasRequest {
            columns: 2,
            ..original
        },
        AtlasRequest {
            cell_scale: [2, 1],
            ..original
        },
        AtlasRequest {
            cell_scale: [1, 2],
            ..original
        },
        AtlasRequest {
            format: CellFormat::Colour,
            ..original
        },
    ] {
        assert!(
            cache.get(&tiles, &clut, &changed).is_none(),
            "stale hit for {changed:?}"
        );
    }
    for (page, half) in [(0, 0), (1, 1)] {
        let mut changed = tiles.clone();
        changed.page = page;
        changed.half = half;
        assert!(cache.get(&changed, &clut, &original).is_none());
    }
    let mut bytes = tiles
        .tile(0)
        .ok_or_else(|| io::Error::other("tile absent"))?
        .to_vec();
    bytes[0] ^= 1;
    let changed = TilePage::new(
        tiles.page,
        tiles.half,
        TileOrigin::MessageLocalBlock,
        &bytes,
        &Limits::default(),
    )?;
    assert!(
        cache.get(&changed, &clut, &original).is_none(),
        "changed local tile pixels reused"
    );

    // GS CLUT unswizzling maps stored word 12 to bank 1 entry 4.
    // Change a fallback colour that is not one of the three SDF palette words.
    let mut palette: [u32; CLUT_ENTRIES] = *clut.raw_words();
    palette[8 + 4] ^= 1;
    let changed_palette = Clut::from_words(palette);
    assert_ne!(
        changed_palette.bank(original.bank),
        clut.bank(original.bank)
    );
    assert_eq!(
        crate::font_glyphs::BankPalette::from_clut(&changed_palette, original.bank),
        crate::font_glyphs::BankPalette::from_clut(&clut, original.bank),
        "only the shipped-tile fallback palette should change"
    );
    assert!(
        cache.get(&tiles, &changed_palette, &original).is_none(),
        "fallback CLUT entry reused"
    );
    // A bank outside the requested atlas cannot change any of its pixels.
    let mut unrelated = *clut.raw_words();
    unrelated[32 + 4] ^= 1;
    let unrelated = Clut::from_words(unrelated);
    assert_eq!(unrelated.bank(original.bank), clut.bank(original.bank));
    assert!(cache.get(&tiles, &unrelated, &original).is_some());
    Ok(())
}

#[test]
fn atlas_budget_evicts_least_recently_used_and_bypasses_large_scales() -> io::Result<()> {
    let (tiles, clut) = fixture()?;
    let mut probe = AtlasCache::default();
    publish(&mut probe, &tiles, &clut, &request(0))?;
    let entry_bytes = probe.retained_bytes;
    let mut cache = AtlasCache::with_byte_limit(2 * entry_bytes);
    let first = publish(&mut cache, &tiles, &clut, &request(0))?;
    publish(&mut cache, &tiles, &clut, &request(1))?;
    assert!(cache.get(&tiles, &clut, &request(0)).is_some());
    publish(&mut cache, &tiles, &clut, &request(2))?;
    assert!(cache.get(&tiles, &clut, &request(1)).is_none());
    assert_eq!(cache.entries.len(), 2);
    assert!(cache.retained_bytes <= cache.byte_limit);
    let retained = cache
        .get(&tiles, &clut, &request(0))
        .ok_or_else(|| io::Error::other("recent atlas evicted"))?;
    assert!(Arc::ptr_eq(&first.pixels, &retained.0.pixels));
    let large = AtlasRequest {
        cell_scale: [8, 8],
        ..request(3)
    };
    let image = publish(&mut cache, &tiles, &clut, &large)?;
    assert_eq!(image.dimensions, [256, 256]);
    assert!(cache.get(&tiles, &clut, &large).is_none());
    assert_eq!(
        cache.entries.len(),
        2,
        "oversized atlas evicted the working set"
    );
    assert!(cache.get(&tiles, &clut, &request(0)).is_some());
    assert!(cache.get(&tiles, &clut, &request(2)).is_some());
    cache.clear();
    assert_eq!(cache.retained_bytes, 0);
    assert!(cache.get(&tiles, &clut, &request(0)).is_none());
    assert_eq!(
        first.pixels.len(),
        32 * 32,
        "eviction damaged a live publication"
    );
    Ok(())
}
