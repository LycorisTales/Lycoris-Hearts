use super::*;

fn synthetic_page(count: usize) -> (TilePage, lycoris_formats::font::Clut) {
    let mut block = Vec::new();
    for tile in 0..count {
        for byte in 0..lycoris_formats::font::TILE_BYTES {
            let low = ((tile * 7 + byte * 3) % 16) as u8;
            let high = ((tile * 5 + byte) % 16) as u8;
            block.push(low | (high << 4));
        }
    }
    let page = match TilePage::new(
        lycoris_formats::font::DIALOGUE_FONT_PAGE,
        0,
        lycoris_formats::font::TileOrigin::FontMember(2),
        &block,
        &lycoris_formats::font::Limits::default(),
    ) {
        Ok(page) => page,
        Err(error) => panic!("{error}"),
    };
    let mut words = [0u32; lycoris_formats::font::CLUT_ENTRIES];
    for (index, word) in words.iter_mut().enumerate() {
        *word = 0x8000_0000 | ((index as u32) * 0x0004_0201);
    }
    (page, lycoris_formats::font::Clut::from_words(words))
}

/// The default mode is not "the same picture": it is the same call. With no
/// outline font and one texel per cell unit this builder must produce the
/// atlas `overlay::font_page_atlas` produces, byte for byte.
#[test]
fn the_default_raster_is_byte_identical_to_the_shipped_tile_atlas() {
    let (page, clut) = synthetic_page(37);
    let key = TextureKey {
        id: 0x0100,
        revision: 7,
    };
    let reference = match crate::overlay::font_page_atlas(
        &page,
        &clut,
        lycoris_formats::font::DIALOGUE_BANK,
        3,
        29,
        16,
        key,
    ) {
        Ok(image) => image,
        Err(error) => panic!("{error}"),
    };
    let (built, sources) = match font_page_atlas_scaled(
        &page,
        &clut,
        &AtlasRequest {
            bank: lycoris_formats::font::DIALOGUE_BANK,
            first: 3,
            count: 29,
            columns: 16,
            key,
            cell_scale: [1, 1],
            format: CellFormat::Colour,
        },
        None,
    ) {
        Ok(pair) => pair,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(built.dimensions, reference.dimensions);
    assert_eq!(built.pixels, reference.pixels);
    assert_eq!(built.key, reference.key);
    assert!(
        sources
            .iter()
            .all(|&source| source == CellSource::ShippedTile)
    );
}

#[test]
fn the_bank_palette_is_the_selected_banks_own_clut_entries() {
    let (_, clut) = synthetic_page(1);
    for bank in 0..lycoris_formats::font::CLUT_BANKS {
        let palette = BankPalette::from_clut(&clut, bank);
        for (index, got) in [
            (BankPalette::OUTLINE_INDEX, palette.outline),
            (BankPalette::FILL_LOW_INDEX, palette.fill_low),
            (BankPalette::FILL_HIGH_INDEX, palette.fill_high),
        ] {
            assert_eq!(clut.entry(bank, index), Some(got));
        }
    }
    // A bank the table does not carry keeps the dialogue's palette rather
    // than inventing one.
    assert_eq!(
        BankPalette::from_clut(&clut, lycoris_formats::font::CLUT_BANKS),
        BankPalette::DIALOGUE
    );
    assert_eq!(BankPalette::default(), BankPalette::DIALOGUE);
    assert_eq!(
        BankPalette::DIALOGUE.outline,
        [OUTLINE_GREY, OUTLINE_GREY, OUTLINE_GREY, OPAQUE_ALPHA]
    );
    assert_eq!(
        BankPalette::DIALOGUE.fill_low,
        [FILL_LOW_GREY, FILL_LOW_GREY, FILL_LOW_GREY, OPAQUE_ALPHA]
    );
    assert_eq!(
        BankPalette::DIALOGUE.fill_high,
        [FILL_GREY, FILL_GREY, FILL_GREY, OPAQUE_ALPHA]
    );
    // A different bank is a different palette and therefore a different
    // cache entry.
    let other = BankPalette::from_clut(&clut, lycoris_formats::font::MESSAGE_BOX_BANK);
    assert_ne!(other, BankPalette::DIALOGUE);
}

/// The exact distance transform the ring is built from, against a brute
/// force over a small field.
#[test]
fn the_distance_transform_is_exact() {
    let (width, height) = (17usize, 13usize);
    let mut mask = vec![false; width * height];
    for &(x, y) in &[(3usize, 2usize), (12, 9), (8, 6), (0, 12), (16, 0)] {
        if let Some(slot) = mask.get_mut(y * width + x) {
            *slot = true;
        }
    }
    let field = euclidean_distance(&mask, width, height, false);
    for y in 0..height {
        for x in 0..width {
            let mut best = f32::INFINITY;
            for sy in 0..height {
                for sx in 0..width {
                    if mask.get(sy * width + sx).copied().unwrap_or(false) {
                        let dx = x as f32 - sx as f32;
                        let dy = y as f32 - sy as f32;
                        best = best.min(dx.mul_add(dx, dy * dy).sqrt());
                    }
                }
            }
            let got = field.get(y * width + x).copied().unwrap_or(f32::NAN);
            assert!((got - best).abs() < 1e-3, "{x},{y}: {got} vs {best}");
        }
    }
}

#[test]
fn the_default_cut_lands_on_the_measured_cell_geometry() {
    let Some(path) = find_cut(DEFAULT_CUT) else {
        eprintln!("skipped: no copy of {} is present", DEFAULT_CUT.label());
        return;
    };
    let mut font = match GlyphFont::load(&path, Some(DEFAULT_CUT)) {
        Ok(font) => font,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(
        font.mapped_glyphs(),
        GLYPH_CHARS.len(),
        "the supplied face carries every mapped character"
    );
    let scale = [4u32, 8u32];
    let width = TILE_WIDTH * scale[0] as usize;
    let height = TILE_HEIGHT * scale[1] as usize;
    let cell = match font.cell('H', scale, BankPalette::DIALOGUE, CellFormat::Colour) {
        Ok(Some(cell)) => cell.pixels.clone(),
        Ok(None) => panic!("'H' has no outline"),
        Err(error) => panic!("{error}"),
    };
    assert_eq!(cell.len(), width * height);

    for texel in &cell {
        assert_eq!(texel[0], texel[1]);
        assert_eq!(texel[1], texel[2]);
        assert!(texel[3] <= OPAQUE_ALPHA);
        assert!(texel[0] == 0 || texel[0] == OUTLINE_GREY || texel[0] >= FILL_LOW_GREY);
    }
    // The two inked boxes, in cell units.
    let box_of = |pick: &dyn Fn([u8; 4]) -> bool| {
        let (mut left, mut right, mut top, mut bottom) = (f32::MAX, 0.0f32, f32::MAX, 0.0f32);
        for y in 0..height {
            for x in 0..width {
                if !cell.get(y * width + x).copied().is_some_and(&pick) {
                    continue;
                }
                let cx = x as f32 / scale[0] as f32;
                let cy = y as f32 / scale[1] as f32;
                left = left.min(cx);
                right = right.max(cx + 1.0 / scale[0] as f32);
                top = top.min(cy);
                bottom = bottom.max(cy + 1.0 / scale[1] as f32);
            }
        }
        [left, right, top, bottom]
    };
    let half = OPAQUE_ALPHA / 2;
    let silhouette = box_of(&|texel| texel[3] > half);
    let fill = box_of(&|texel| texel[0] >= FILL_LOW_GREY && texel[3] > half);
    // The per-glyph fit puts 'H' on the shipped 'H''s own fill box.
    let want = match shipped_fill_for('H') {
        Some(row) => row.fill,
        None => panic!("'H' is not in SHIPPED_FILL"),
    };
    for (name, got, expect) in [
        ("left", fill[0], want[0]),
        ("right", fill[1], want[1]),
        ("top", fill[2], want[2]),
        ("bottom", fill[3], want[3]),
    ] {
        assert!(
            (got - expect).abs() < 0.35,
            "'H''s fill {name} is the shipped art's {expect}, got {got}"
        );
    }
    // For H, the per-glyph fit remains within one third of a cell unit of the family-wide constants.
    assert!(
        (fill[3] - FILL_BOTTOM).abs() < 0.5,
        "the fill's bottom is the shipped {FILL_BOTTOM}, got {}",
        fill[3]
    );
    assert!(
        (fill[3] - fill[2] - FILL_CAP_HEIGHT).abs() < 0.6,
        "the fill's cap height is the shipped {FILL_CAP_HEIGHT}, got {}",
        fill[3] - fill[2]
    );
    for (name, got) in [
        ("right", silhouette[1] - fill[1]),
        ("top", fill[2] - silhouette[2]),
        ("bottom", silhouette[3] - fill[3]),
    ] {
        assert!(
            (got - OUTLINE_RING).abs() < 0.35,
            "the {name} ring is the shipped {OUTLINE_RING}, got {got}"
        );
    }
    // The cell's own left cut, and the left ring it produces.
    assert!(
        silhouette[0] >= CELL_LEFT - 1.0 / scale[0] as f32,
        "nothing is inked left of {CELL_LEFT}, got {}",
        silhouette[0]
    );
    assert!(silhouette[1] < TILE_WIDTH as f32, "the cell is not overrun");
}

/// Every mapped glyph lands on **the shipped art's own fill box**.
///
/// This is the per-glyph fit, and it is the whole of it: [`SHIPPED_FILL`]
/// is a measurement of disc file 26, [`GlyphFont::placement`] solves the
/// two scales and the two offsets from it, and the drawn cell is asserted
/// against the same box here, on all four sides, for all 95 glyphs.
#[test]
fn every_glyph_lands_on_the_shipped_arts_own_fill_box() {
    let Some(path) = find_cut(DEFAULT_CUT) else {
        eprintln!("skipped: no copy of {} is present", DEFAULT_CUT.label());
        return;
    };
    let mut font = match GlyphFont::load(&path, Some(DEFAULT_CUT)) {
        Ok(font) => font,
        Err(error) => panic!("{error}"),
    };
    assert!(font.per_glyph_fit(), "the fit is on by default");
    let scale = [4u32, 8u32];
    let width = TILE_WIDTH * scale[0] as usize;
    let height = TILE_HEIGHT * scale[1] as usize;
    let half = OPAQUE_ALPHA / 2;
    let texel = [1.0 / scale[0] as f32, 1.0 / scale[1] as f32];
    let mut worst = [0.0f32; 4];
    let mut total = [0.0f32; 4];
    for &(word, ch) in GLYPH_CHARS.iter() {
        let want = match shipped_fill(word) {
            Some(row) => {
                assert_eq!(row.ch, ch, "{word:#06x} names {:?} not {ch:?}", row.ch);
                row.fill
            }
            None => panic!("{ch:?} ({word:#06x}) is not in SHIPPED_FILL"),
        };
        let cell = match font.cell(ch, scale, BankPalette::DIALOGUE, CellFormat::Colour) {
            Ok(Some(cell)) => cell.pixels.clone(),
            Ok(None) => panic!("{ch:?} has no cell"),
            Err(error) => panic!("{error}"),
        };
        assert_eq!(cell.len(), width * height);
        let (mut left, mut right, mut top, mut bottom) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for y in 0..height {
            for x in 0..width {
                let inked = cell
                    .get(y * width + x)
                    .is_some_and(|t| t[0] >= FILL_LOW_GREY && t[3] > half);
                if !inked {
                    continue;
                }
                left = left.min(x as f32 * texel[0]);
                right = right.max((x + 1) as f32 * texel[0]);
                top = top.min(y as f32 * texel[1]);
                bottom = bottom.max((y + 1) as f32 * texel[1]);
            }
        }
        assert!(left.is_finite(), "{ch:?} inked no fill");
        assert!(
            left >= CELL_LEFT,
            "{ch:?} inks left of the cut at {CELL_LEFT}: {left}"
        );
        // The drawn box is measured at whole cell texels — a quarter of a
        // cell column and an eighth of a cell row here — so it is allowed
        // to overshoot the target by that, and the fit itself has to be
        // inside half a cell unit on every side.
        for (index, (name, got, expect)) in [
            ("left", left, want[0]),
            ("right", right, want[1]),
            ("top", top, want[2]),
            ("bottom", bottom, want[3]),
        ]
        .into_iter()
        .enumerate()
        {
            let error = (got - expect).abs();
            assert!(
                error < 0.5,
                "{ch:?} ({word:#06x}) fill {name}: shipped {expect}, drew {got}"
            );
            worst[index] = worst[index].max(error);
            total[index] += error;
        }
    }
    let count = GLYPH_CHARS.len() as f32;
    for (index, name) in ["left", "right", "top", "bottom"].into_iter().enumerate() {
        let mean = total[index] / count;
        assert!(
            mean < 0.2,
            "mean |{name} error| over 95 glyphs is {mean} cell units (worst {})",
            worst[index]
        );
    }
}

/// The fallback rule, which a face the table does not cover still uses:
/// every mapped glyph at [`PEN_ORIGIN`] plus its own left side bearing,
/// with the 95 of them keeping the shipped art's own **median** left edge,
/// [`FILL_LEFT`].
///
/// Before the per-glyph fit this was the whole placement. It is measured
/// through [`GlyphFont::without_per_glyph_fit`], which is also how the
/// evidence note's before-and-after comes out of one binary.
#[test]
fn the_fallback_rule_is_the_pen_origin_plus_the_cuts_own_bearing() {
    let Some(path) = find_cut(DEFAULT_CUT) else {
        eprintln!("skipped: no copy of {} is present", DEFAULT_CUT.label());
        return;
    };
    let mut font = match GlyphFont::load(&path, Some(DEFAULT_CUT)) {
        Ok(font) => font.without_per_glyph_fit(),
        Err(error) => panic!("{error}"),
    };
    assert!(!font.per_glyph_fit());
    let scale = [4u32, 8u32];
    let width = TILE_WIDTH * scale[0] as usize;
    let height = TILE_HEIGHT * scale[1] as usize;
    let half = OPAQUE_ALPHA / 2;
    let mut lefts = Vec::new();
    let mut residuals = Vec::new();
    for &(_, ch) in GLYPH_CHARS.iter() {
        let bearing = match font.bearing(ch) {
            Some(bearing) => bearing,
            None => panic!("{ch:?} has no outline"),
        };
        let cell = match font.cell(ch, scale, BankPalette::DIALOGUE, CellFormat::Colour) {
            Ok(Some(cell)) => cell.pixels.clone(),
            Ok(None) => panic!("{ch:?} has no cell"),
            Err(error) => panic!("{error}"),
        };
        assert_eq!(cell.len(), width * height);
        let mut left = f32::MAX;
        for y in 0..height {
            for x in 0..width {
                let inked = cell
                    .get(y * width + x)
                    .is_some_and(|t| t[0] >= FILL_LOW_GREY && t[3] > half);
                if inked {
                    left = left.min(x as f32 / scale[0] as f32);
                }
            }
        }
        assert!(left.is_finite(), "{ch:?} inked no fill");
        assert!(
            left >= CELL_LEFT,
            "{ch:?} inks left of the cut at {CELL_LEFT}: {left}"
        );
        assert!(
            left >= PEN_ORIGIN - 1.0 / scale[0] as f32,
            "{ch:?} starts left of the pen origin {PEN_ORIGIN}: {left}"
        );
        lefts.push(left);
        residuals.push(left - (PEN_ORIGIN + bearing));
    }
    assert_eq!(lefts.len(), GLYPH_CHARS.len());
    // A squeezed glyph (one whose silhouette would overrun the cell) is
    // drawn a little narrower, so its bearing shrinks with it; everything
    // else lands on the rule to within one cell texel.
    let worst = residuals.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
    let mean = residuals.iter().map(|v| v.abs()).sum::<f32>() / residuals.len() as f32;
    assert!(mean < 0.2, "mean |residual| {mean} cell columns");
    assert!(worst < 0.7, "worst |residual| {worst} cell columns");
    let mut sorted = lefts.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(f32::NAN);
    assert!(
        (median - FILL_LEFT).abs() < 0.4,
        "the median left edge is still the shipped {FILL_LEFT}, got {median}"
    );
    let average = lefts.iter().sum::<f32>() / lefts.len() as f32;
    let variance = lefts
        .iter()
        .map(|v| (v - average) * (v - average))
        .sum::<f32>()
        / lefts.len() as f32;
    assert!(
        variance.sqrt() > 0.5,
        "the placement carries the cut's own bearings, so it is not flush: sd {}",
        variance.sqrt()
    );
}

/// **The cell density is a measurement, not a preference.**
///
/// The stored field is the exact transform sampled every `1 / scale` cell
/// units and quantised to a byte; the fragment shader reads it back
/// bilinearly. What matters is how far that reconstruction moves the two
/// edges the shader thresholds — the fill's at 0 and the silhouette's at
/// `OUTLINE_RING` — because that displacement, in cell units, is the whole
/// error of the path. It is measured here over every mapped glyph, in the
/// band the shader can reach, and reported in plane units and in pixels of
/// the 1280x720 capture (1.5 pixels per plane unit).
#[test]
fn the_stored_field_reconstructs_the_two_edges() {
    let Some(path) = find_cut(DEFAULT_CUT) else {
        eprintln!("skipped: no copy of {} is present", DEFAULT_CUT.label());
        return;
    };
    let mut font = match GlyphFont::load(&path, Some(DEFAULT_CUT)) {
        Ok(font) => font,
        Err(error) => panic!("{error}"),
    };
    // 1.5 picture pixels per plane unit at the 1280x720 capture's 960-unit
    // plane; one cell unit is 22/32 of a plane unit across, 44/32 down.
    let across = 22.0 / TILE_WIDTH as f32;
    let down = 44.0 / TILE_HEIGHT as f32;
    let mut rows = Vec::new();
    for candidate in [1u32, 2, 4] {
        let scale = [candidate, candidate * CELL_ASPECT];
        // One bucket per thresholded edge: the fill's at 0 and the
        // silhouette's at OUTLINE_RING. Only samples the reconstruction can
        // actually move across the threshold are scored — half a cell unit
        // either side — because an error in the middle of the ring, where
        // both tests already agree, cannot change a pixel.
        let mut errors: [Vec<f32>; 2] = [Vec::new(), Vec::new()];
        for &(_, ch) in GLYPH_CHARS.iter() {
            let Ok(Some((field, side, grid))) = font.glyph_field(ch, scale) else {
                continue;
            };
            let stored = font.store_field(&field, side, grid, scale);
            let width = TILE_WIDTH * scale[0] as usize;
            let height = TILE_HEIGHT * scale[1] as usize;
            let g = grid as f32;
            // Compare at the internal grid's own samples — four times as
            // many as the stored ones across, eight times down — so the
            // measurement is of the reconstruction and not of the storage
            // points, where it is exact by construction.
            for iy in 0..side {
                for ix in 0..side {
                    let exact =
                        field.values.get(iy * side + ix).copied().unwrap_or(0.0) / g - font.grow;
                    let Some(edge) = [0.0f32, OUTLINE_RING]
                        .into_iter()
                        .position(|edge| (exact - edge).abs() <= 0.5)
                    else {
                        continue;
                    };
                    // Where the stored cell would be read, in stored-texel
                    // sample space, for this internal texel's centre.
                    let sx = (ix as f32 + 0.5) * scale[0] as f32 / g - 0.5;
                    let sy = (iy as f32 + 0.5) * scale[1] as f32 / g - 0.5;
                    let read = bilinear_stored(&stored.pixels, width, height, sx, sy);
                    if let Some(bucket) = errors.get_mut(edge) {
                        bucket.push((read - exact).abs());
                    }
                }
            }
        }
        let summary = |bucket: &mut Vec<f32>| {
            bucket.sort_by(f32::total_cmp);
            let count = bucket.len();
            let mean = bucket.iter().map(|&e| f64::from(e)).sum::<f64>() / count.max(1) as f64;
            let pick = |q: f64| {
                bucket
                    .get(((count as f64 * q) as usize).min(count.saturating_sub(1)))
                    .copied()
                    .unwrap_or(0.0)
            };
            (
                count,
                mean,
                pick(0.999),
                bucket.last().copied().unwrap_or(0.0),
            )
        };
        let mut fill_bucket = std::mem::take(&mut errors[0]);
        let mut ring_bucket = std::mem::take(&mut errors[1]);
        let fill = summary(&mut fill_bucket);
        let ring = summary(&mut ring_bucket);
        rows.push((candidate, fill, ring));
        for (name, (count, mean, p999, worst)) in [("fill", fill), ("ring", ring)] {
            println!(
                "cell {}x{} {name} edge: mean {mean:.4}, p99.9 {p999:.4}, worst {worst:.4} \
                 cell units = {:.3} px across / {:.3} px down at the 1280x720 capture, over \
                 {count} samples",
                TILE_WIDTH * scale[0] as usize,
                TILE_HEIGHT * scale[1] as usize,
                worst * across * 1.5,
                worst * down * 1.5,
            );
        }
    }
    let (_, fill, ring) = match rows
        .iter()
        .find(|(candidate, ..)| *candidate == DEFAULT_CELL_SCALE)
    {
        Some(row) => *row,
        None => panic!("the default density was not measured"),
    };
    for (name, (count, mean, p999, worst)) in [("fill", fill), ("ring", ring)] {
        assert!(count > 50_000, "{name}: only {count} samples were compared");
        // A twentieth of a picture pixel across at the capture size on
        // average, a fifth on all but one sample in a thousand. The mean's
        // floor is the internal grid's own eighth-of-a-cell-unit staircase,
        // which the colour raster shares: 128x256 improves the tail twofold
        // and the mean by only half as much, at four times the texture.
        assert!(mean < 0.035, "{name}: the mean displacement is {mean}");
        assert!(p999 < 0.2, "{name}: the 99.9th percentile is {p999}");
        // The worst is a corner apex or a medial-axis crease, where the
        // field is not locally linear and no sampled field can be.
        assert!(worst < 0.4, "{name}: the worst displacement is {worst}");
    }
    // Denser is tighter, which is why the setting is still offered.
    for pair in rows.windows(2) {
        let (a, b) = match (pair.first(), pair.get(1)) {
            (Some(a), Some(b)) => (a, b),
            _ => continue,
        };
        assert!(b.1.3 < a.1.3, "{}x is not tighter than {}x", b.0, a.0);
        assert!(b.2.3 < a.2.3, "{}x is not tighter than {}x", b.0, a.0);
    }
}

/// Read a stored field cell back the way the fragment shader does.
fn bilinear_stored(pixels: &[[u8; 4]], width: usize, height: usize, x: f32, y: f32) -> f32 {
    if width == 0 || height == 0 {
        return 0.0;
    }
    let x = x.clamp(0.0, (width - 1) as f32);
    let y = y.clamp(0.0, (height - 1) as f32);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as usize, y0 as usize);
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let at = |x: usize, y: usize| {
        decode_distance(pixels.get(y * width + x).map_or(128, |texel| texel[0]))
    };
    let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * fx;
    let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * fx;
    top + (bottom - top) * fy
}

/// **The geometry guard.** The colour raster's two thresholded, box-filtered
/// coverages were the law this option was measured against, and the field
/// has to reproduce them: thresholded at the same two offsets, at the same
/// 32x64 cell, the field's fill and silhouette are the colour cell's own,
/// and every texel they disagree on is within one texel of the edge.
#[test]
fn the_field_thresholded_at_the_tile_cell_is_the_colour_rasters_coverage() {
    let Some(path) = find_cut(DEFAULT_CUT) else {
        eprintln!("skipped: no copy of {} is present", DEFAULT_CUT.label());
        return;
    };
    let mut font = match GlyphFont::load(&path, Some(DEFAULT_CUT)) {
        Ok(font) => font,
        Err(error) => panic!("{error}"),
    };
    // One texel per cell unit across, two down: the density the colour
    // raster shipped at, so the comparison is against that exact picture.
    let scale = [1u32, CELL_ASPECT];
    let width = TILE_WIDTH * scale[0] as usize;
    let height = TILE_HEIGHT * scale[1] as usize;
    let half = OPAQUE_ALPHA / 2;
    let (mut compared, mut differing) = (0u64, 0u64);
    for &(_, ch) in GLYPH_CHARS.iter() {
        let colour = match font.cell(ch, scale, BankPalette::DIALOGUE, CellFormat::Colour) {
            Ok(Some(cell)) => cell.pixels.clone(),
            Ok(None) => continue,
            Err(error) => panic!("{error}"),
        };
        let stored = match font.cell(ch, scale, BankPalette::DIALOGUE, CellFormat::SignedDistance) {
            Ok(Some(cell)) => cell.pixels.clone(),
            Ok(None) => panic!("{ch:?} has a colour cell but no field"),
            Err(error) => panic!("{error}"),
        };
        assert_eq!(colour.len(), stored.len());
        for y in 0..height {
            for x in 0..width {
                let index = y * width + x;
                let texel = colour.get(index).copied().unwrap_or_default();
                let distance = decode_distance(stored.get(index).copied().unwrap_or_default()[0]);
                // The shader's own two tests, and the shipped cut.
                let inked = (x as f32) >= CELL_LEFT * scale[0] as f32;
                let want_fill = inked && distance <= 0.0;
                let want_ring = inked && distance <= OUTLINE_RING;
                let got_fill = texel[0] >= FILL_LOW_GREY && texel[3] > half;
                let got_ring = texel[3] > half;
                compared += 1;
                for (want, got, edge) in [
                    (want_fill, got_fill, 0.0f32),
                    (want_ring, got_ring, OUTLINE_RING),
                ] {
                    if want == got {
                        continue;
                    }
                    differing += 1;
                    assert!(
                        (distance - edge).abs() <= 1.0,
                        "{ch:?} texel {x},{y}: the field says {distance:.3} cell units and \
                         the colour raster disagrees more than one texel from the {edge} edge"
                    );
                }
            }
        }
    }
    assert!(compared > 100_000, "only {compared} texels were compared");
    // Disagreement is confined to the two edges, so it is a small share of
    // the cell rather than a different shape.
    assert!(
        differing * 20 < compared,
        "{differing} of {compared} texels disagree, which is more than an edge"
    );
    println!("{differing} of {compared} texel tests differ, every one within one texel of an edge");
}

fn cache_test_font() -> io::Result<Option<GlyphFont>> {
    let path = std::env::var_os("LYCORIS_TEST_TEKTON_FONT")
        .map(std::path::PathBuf::from)
        .or_else(|| find_cut(DEFAULT_CUT));
    path.map(|path| GlyphFont::load(&path, Some(DEFAULT_CUT)))
        .transpose()
}

#[test]
fn composed_atlas_reuse_matches_the_original_assembler_and_invalidates_a_changed_fit()
-> io::Result<()> {
    let Some(mut cached) = cache_test_font()? else {
        eprintln!("skipped: no installed or explicitly supplied Tekton font");
        return Ok(());
    };
    let Some(mut uncached) = cache_test_font()?.map(GlyphFont::without_atlas_cache) else {
        return Ok(());
    };
    let (page, clut) = synthetic_page(141);
    let request = AtlasRequest {
        bank: lycoris_formats::font::DIALOGUE_BANK,
        first: 0,
        count: 141,
        columns: 16,
        key: TextureKey { id: 1, revision: 1 },
        cell_scale: [DEFAULT_CELL_SCALE, DEFAULT_CELL_SCALE * CELL_ASPECT],
        format: CellFormat::SignedDistance,
    };
    let reference = assemble_font_page_atlas(&page, &clut, &request, Some(&mut uncached))?;
    assert!(reference.1.contains(&CellSource::Outline));
    assert!(reference.1.contains(&CellSource::ShippedTile));
    let cold = font_page_atlas_scaled(&page, &clut, &request, Some(&mut cached))?;
    let retained = font_page_atlas_scaled(&page, &clut, &request, Some(&mut cached))?;
    assert_eq!(cold, reference);
    assert_eq!(retained, reference);
    assert!(std::sync::Arc::ptr_eq(&cold.0.pixels, &retained.0.pixels));
    let new_key = AtlasRequest {
        key: TextureKey {
            id: 99,
            revision: 42,
        },
        ..request
    };
    let rekeyed = font_page_atlas_scaled(&page, &clut, &new_key, Some(&mut cached))?;
    let expected = assemble_font_page_atlas(&page, &clut, &new_key, Some(&mut uncached))?;
    assert_eq!(rekeyed, expected);
    assert!(std::sync::Arc::ptr_eq(&cold.0.pixels, &rekeyed.0.pixels));

    let mut cached = cached.without_per_glyph_fit();
    let mut uncached = uncached.without_per_glyph_fit();
    let changed = font_page_atlas_scaled(&page, &clut, &request, Some(&mut cached))?;
    let expected = assemble_font_page_atlas(&page, &clut, &request, Some(&mut uncached))?;
    assert_eq!(changed, expected);
    assert!(!std::sync::Arc::ptr_eq(&cold.0.pixels, &changed.0.pixels));
    Ok(())
}
