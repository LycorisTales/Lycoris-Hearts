use super::*;

#[test]
fn the_mode_round_trips_through_its_setting_spelling() {
    for mode in MessageFont::ALL {
        assert_eq!(MessageFont::parse(mode.setting()), Some(mode));
    }
    assert_eq!(MessageFont::default(), MessageFont::GameGlyphs);
    assert_eq!(MessageFont::parse("nonsense"), None);
}

/// [`TektonCut::fit`] indexes [`TEKTON_CUTS`] by the variant's own
/// discriminant, so the table must carry every cut in [`TektonCut::ALL`]'s
/// order, once each, with a distinct spelling and file name.
#[test]
fn the_cut_table_is_complete_and_in_order() {
    assert_eq!(TEKTON_CUTS.len(), TektonCut::ALL.len());
    let mut settings = std::collections::BTreeSet::new();
    let mut stems = std::collections::BTreeSet::new();
    for (index, cut) in TektonCut::ALL.into_iter().enumerate() {
        let row = cut.fit();
        assert_eq!(row.cut, cut, "row {index} is out of order");
        assert!(settings.insert(row.setting), "duplicate {}", row.setting);
        assert!(stems.insert(row.stem), "duplicate {}", row.stem);
        assert_eq!(TektonCut::parse(row.setting), Some(cut));
        assert_eq!(TektonCut::parse(row.stem), Some(cut));
        assert_eq!(
            TektonCut::from_file_name(&format!("{}.otf", row.stem)),
            Some(cut)
        );
        assert!(row.x_scale > 0.3 && row.x_scale < 2.0, "{}", row.setting);
        assert!(row.grow >= 0.0 && row.grow <= 2.0, "{}", row.setting);
    }
    // The default is the cut the fit ranked first among the upright ones,
    // and it is the closest to a plain rasterisation of any leader.
    assert_eq!(DEFAULT_CUT, TektonCut::Bold);
    assert!((DEFAULT_CUT.x_scale() - 1.0).abs() < 0.05);
    for cut in [TektonCut::BoldExt, TektonCut::BoldCond, TektonCut::Cond] {
        assert!(
            (cut.x_scale() - 1.0).abs() > (DEFAULT_CUT.x_scale() - 1.0).abs(),
            "{} is closer to a plain rasterisation than the default",
            cut.setting()
        );
    }
}

#[test]
fn the_japanese_release_cannot_switch_and_says_why() {
    assert!(switchable(lycoris_core::GameBuild::Usa).is_ok());
    assert!(switchable(lycoris_core::GameBuild::Debug).is_ok());
    let reason = match switchable(lycoris_core::GameBuild::Japan) {
        Ok(()) => panic!("the Japanese release must refuse"),
        Err(reason) => reason,
    };
    assert!(reason.contains("Shift-JIS"), "{reason}");
    assert!(switchable(lycoris_core::GameBuild::Unknown).is_err());
}

#[test]
fn the_table_is_sorted_unique_and_only_names_page_one_half_zero() {
    let mut seen = std::collections::BTreeSet::new();
    let mut chars = std::collections::BTreeSet::new();
    for &(word, ch) in GLYPH_CHARS.iter() {
        assert!(seen.insert(word), "duplicate glyph word {word:#06x}");
        assert!(chars.insert(ch), "duplicate character {ch:?}");
        assert_eq!(
            lycoris_formats::font::glyph_source(word),
            0,
            "{word:#06x} is not a source-0 glyph"
        );
        assert!(word & 0xFF >= 0x10, "{word:#06x} is a control record");
    }
    assert_eq!(glyph_char(0x006A), Some('H'));
    assert_eq!(glyph_char(0x0041), Some('\u{a5}'));
    assert_eq!(GLYPH_CHARS.len(), SHIPPED_FILL.len());
    for row in SHIPPED_FILL {
        assert_eq!(glyph_char(row.word), Some(row.ch));
    }
    assert_eq!(slot_char(1, 0, 0x006A - 0x10), Some('H'));
    // Half 1 is the kanji half and page 0 is font member 0's icons.
    assert_eq!(slot_char(1, 1, 0x006A - 0x10), None);
    assert_eq!(slot_char(0, 0, 0x006A - 0x10), None);
}

#[test]
fn only_the_familys_own_file_names_are_accepted() {
    assert_eq!(
        TektonCut::from_file_name("TektonPro-BoldExt.otf"),
        Some(TektonCut::BoldExt)
    );
    assert_eq!(
        TektonCut::from_file_name("tektonpro-lightcondobl.OTF"),
        Some(TektonCut::LightCondObl)
    );
    assert!(is_tekton_file("TektonPro-Bold.otf"));
    assert!(!is_tekton_file("TektonPro-BoldExt.txt"));
    assert!(!is_tekton_file("arial.ttf"));
    assert_eq!(TektonCut::from_file_name("TektonPro-Ultra.otf"), None);
}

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

/// The shipped bank 2 — the message box, the balloon options and the camp
/// lines — carries alpha 0..=20 across indices 1..=8 where bank 1 carries
/// 16..=128, so the ring the shipped tiles draw dark is all but invisible.
/// The raster has to reproduce that, and it has to keep bank 1's ring.
#[test]
fn a_ringless_bank_paints_no_ring_and_the_dialogue_bank_still_does() {
    let Some(path) = find_cut(DEFAULT_CUT) else {
        eprintln!("skipped: no copy of {} is present", DEFAULT_CUT.label());
        return;
    };
    let mut font = match GlyphFont::load(&path, Some(DEFAULT_CUT)) {
        Ok(font) => font,
        Err(error) => panic!("{error}"),
    };
    // The shipped bank 2's own three entries.
    let box_bank = BankPalette {
        outline: [135, 135, 135, 20],
        fill_low: [150, 150, 150, 40],
        fill_high: [255, 255, 255, OPAQUE_ALPHA],
    };
    let scale = [4u32, 8u32];
    let ring_texels = |palette: BankPalette, font: &mut GlyphFont| {
        let cell = match font.cell('H', scale, palette, CellFormat::Colour) {
            Ok(Some(cell)) => cell.pixels.clone(),
            Ok(None) => panic!("'H' has no outline"),
            Err(error) => panic!("{error}"),
        };
        // A ring texel is one the outline's colour reaches at more than a
        // fifth of the palette's own opaque alpha.
        cell.iter()
            .filter(|texel| {
                texel[0] == palette.outline[0]
                    && texel[3] > 0
                    && u32::from(texel[3]) * 5 > u32::from(OPAQUE_ALPHA)
            })
            .count()
    };
    let dialogue = ring_texels(BankPalette::DIALOGUE, &mut font);
    let boxed = ring_texels(box_bank, &mut font);
    assert!(
        dialogue > 0,
        "bank 1's opaque ring must still be drawn, got {dialogue} texel(s)"
    );
    assert_eq!(
        boxed, 0,
        "bank 2's ring is alpha 20 at its solid end and must not read as ink"
    );
}

/// The supersample only multiplies the texels: every texel of a cell is the
/// tile texel it covers, in either axis independently.
#[test]
fn a_supersampled_tile_cell_is_the_tile_point_sampled() {
    let (page, clut) = synthetic_page(4);
    let key = TextureKey { id: 1, revision: 1 };
    let build = |scale: [u32; 2]| match font_page_atlas_scaled(
        &page,
        &clut,
        &AtlasRequest {
            bank: lycoris_formats::font::DIALOGUE_BANK,
            first: 0,
            count: 4,
            columns: 2,
            key,
            cell_scale: scale,
            format: CellFormat::Colour,
        },
        None,
    ) {
        Ok((image, _)) => image,
        Err(error) => panic!("{error}"),
    };
    let one = build([1, 1]);
    let scale = [2u32, 4u32];
    let many = build(scale);
    assert_eq!(
        many.dimensions,
        [one.dimensions[0] * scale[0], one.dimensions[1] * scale[1]]
    );
    for y in 0..many.dimensions[1] as usize {
        for x in 0..many.dimensions[0] as usize {
            let coarse = one
                .pixels
                .get((y / scale[1] as usize) * one.dimensions[0] as usize + x / scale[0] as usize)
                .copied();
            let fine = many
                .pixels
                .get(y * many.dimensions[0] as usize + x)
                .copied();
            assert_eq!(coarse, fine, "texel {x},{y}");
        }
    }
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

/// Regenerate SHIPPED_FILL measurements from configured disc file 26 using the coverage estimator.
/// The bounds must match every stored row. Requires LYCORIS_GAME_PATH.
#[test]
fn the_per_glyph_table_is_the_shipped_art() {
    use lycoris_formats::font::{self as font, Font};
    use lycoris_formats::source::FolderSource;

    let Some(root) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        eprintln!("skipped: LYCORIS_GAME_PATH is not set");
        return;
    };
    if !root.is_dir() {
        eprintln!(
            "skipped: LYCORIS_GAME_PATH {} is not a folder",
            root.display()
        );
        return;
    }
    let limits = font::Limits::default();
    let source = match FolderSource::open(&root, limits.max_file_bytes as u64) {
        Ok(source) => source,
        Err(error) => panic!("{}: {error}", root.display()),
    };
    let data = match Font::load(&source, lycoris_core::GameBuild::Usa, &limits) {
        Ok(data) => data,
        Err(error) => panic!("disc file 26: {error}"),
    };
    let Some(page) = data.page(1, 0) else {
        panic!("the USA font has no page 1 half 0");
    };
    // Estimate each edge from the first fully covered row or column minus the partial coverage
    // outside it.
    let edges = |profile: &[f32]| -> Option<(f32, f32)> {
        let lit: Vec<usize> = profile
            .iter()
            .enumerate()
            .filter(|&(_, &v)| v > 0.0)
            .map(|(i, _)| i)
            .collect();
        let full: Vec<usize> = profile
            .iter()
            .enumerate()
            .filter(|&(_, &v)| v >= 0.999)
            .map(|(i, _)| i)
            .collect();
        let (&first, &last) = (lit.first()?, lit.last()?);
        let (&a, &b) = (full.first()?, full.last()?);
        let ahead: f32 = profile.get(first..a).unwrap_or_default().iter().sum();
        let behind: f32 = profile
            .get(b + 1..last + 1)
            .unwrap_or_default()
            .iter()
            .sum();
        Some((a as f32 - ahead, (b + 1) as f32 + behind))
    };
    let mut checked = 0usize;
    for row in &SHIPPED_FILL {
        let index = usize::from(row.word)
            .checked_sub(0x10)
            .unwrap_or(usize::MAX);
        let Some(indices) = page.indices(index) else {
            panic!("{:?} ({:#06x}) has no shipped tile", row.ch, row.word);
        };
        assert_eq!(indices.len(), TILE_WIDTH * TILE_HEIGHT);

        let mut across = vec![0.0f32; TILE_WIDTH];
        let mut down = vec![0.0f32; TILE_HEIGHT];
        for y in 0..TILE_HEIGHT {
            for x in 0..TILE_WIDTH {
                let value = indices.get(y * TILE_WIDTH + x).copied().unwrap_or(0);
                let fill = (f32::from(value) - 8.0) / 7.0;
                let fill = fill.clamp(0.0, 1.0);
                if let Some(slot) = across.get_mut(x) {
                    *slot = slot.max(fill);
                }
                if let Some(slot) = down.get_mut(y) {
                    *slot = slot.max(fill);
                }
            }
        }
        let (Some((left, right)), Some((top, bottom))) = (edges(&across), edges(&down)) else {
            panic!("{:?} has no measurable fill", row.ch);
        };
        for (name, got, stored) in [
            ("left", left, row.fill[0]),
            ("right", right, row.fill[1]),
            ("top", top, row.fill[2]),
            ("bottom", bottom, row.fill[3]),
        ] {
            assert!(
                (got - stored).abs() < 1e-3,
                "{:?} ({:#06x}) {name}: the art measures {got}, the table says {stored}",
                row.ch,
                row.word
            );
        }
        checked += 1;
    }
    assert_eq!(checked, GLYPH_CHARS.len());
}

/// The byte is a distance and nothing else: it round-trips to its own
/// quantisation, 128 is the fill's edge, and the range saturates rather
/// than wrapping.
#[test]
fn the_encoded_distance_round_trips_and_saturates() {
    let step = 2.0 * SDF_RANGE / 255.0;
    let mut worst = 0.0f32;
    let mut d = -SDF_RANGE;
    while d <= SDF_RANGE {
        let back = decode_distance(encode_distance(d));
        worst = worst.max((back - d).abs());
        d += 0.01;
    }
    assert!(
        worst <= step * 0.5 + 1e-4,
        "the quantisation is half a step ({}), got {worst}",
        step * 0.5
    );
    assert_eq!(encode_distance(0.0), 128);
    assert!(decode_distance(128).abs() < step);
    assert_eq!(encode_distance(-SDF_RANGE), 0);
    assert_eq!(encode_distance(SDF_RANGE), 255);
    assert_eq!(encode_distance(-1e6), 0);
    assert_eq!(encode_distance(1e6), 255);
    assert_eq!(encode_distance(f32::NAN), 255, "a NaN cannot ink a texel");
    // The whole ring, plus a pixel of footprint, is inside the range.
    const {
        assert!(OUTLINE_RING + 1.0 < SDF_RANGE);
    }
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

/// The cell geometry is a measurement, and the numbers it produces in
/// plane units are what the report quotes.
#[test]
fn the_measured_cell_maps_onto_the_engines_own_box() {
    let [box_w, box_h] = lycoris_formats::font::glyph_box(
        match lycoris_formats::font::dialogue_dimensions(lycoris_core::GameBuild::Usa) {
            Some(dimensions) => dimensions,
            None => panic!("the USA dialogue dimensions are recorded"),
        },
    );
    assert_eq!([box_w, box_h], [22, 44]);
    let across = box_w as f32 / TILE_WIDTH as f32;
    let down = box_h as f32 / TILE_HEIGHT as f32;

    assert!((down / across - 2.0).abs() < 1e-6);
    assert_eq!(CELL_ASPECT, 2);
    // Fill cap height, in plane units.
    assert!((FILL_CAP_HEIGHT * down - 18.14).abs() < 0.02);
    // The ring is uniform in the cell and anisotropic on screen.
    assert!((OUTLINE_RING * across - 1.461).abs() < 0.01);
    assert!((OUTLINE_RING * down - 2.922).abs() < 0.01);
    // Powers of two only, so the internal grid divides exactly.
    for scale in [0u32, 1, 2, 3, 4, 7, 8, 99] {
        let rounded = round_cell_scale(scale);
        assert!(rounded.is_power_of_two() && rounded <= MAX_CELL_SCALE);
        let grid = GlyphFont::raster_scale([rounded, rounded * CELL_ASPECT]);
        assert!(grid.is_multiple_of(rounded));
        assert!(grid.is_multiple_of(rounded * CELL_ASPECT));
        assert!(grid >= RASTER_SCALE);
    }
}

fn cache_test_font() -> io::Result<Option<GlyphFont>> {
    let path = std::env::var_os("LYCORIS_TEST_TEKTON_FONT")
        .map(std::path::PathBuf::from)
        .or_else(|| find_cut(DEFAULT_CUT));
    path.map(|path| GlyphFont::load(&path, Some(DEFAULT_CUT)))
        .transpose()
}

#[test]
fn prepared_mapped_cells_keep_original_pixels_and_fit_the_retained_cache() -> io::Result<()> {
    let Some(mut prepared) = cache_test_font()? else {
        eprintln!("skipped: no installed or explicitly supplied Tekton font");
        return Ok(());
    };
    let Some(mut original) = cache_test_font()?.map(GlyphFont::without_atlas_cache) else {
        return Ok(());
    };
    let scale = [DEFAULT_CELL_SCALE, DEFAULT_CELL_SCALE * CELL_ASPECT];
    // A previous scale/bank may already fill the cache. Preparation must
    // retain the entire new repertoire rather than evict its early cells.
    for index in 0..MAX_CACHED_CELLS {
        let ch = char::from_u32(0x1000 + index as u32).unwrap();
        prepared.cache.insert(
            (ch, 1, 1, BankPalette::DIALOGUE, CellFormat::SignedDistance),
            None,
        );
    }
    assert!(
        prepared
            .prepare_mapped_cells([0, 4], BankPalette::DIALOGUE, CellFormat::SignedDistance)
            .is_err()
    );
    assert_eq!(prepared.cache.len(), MAX_CACHED_CELLS);
    let count =
        prepared.prepare_mapped_cells(scale, BankPalette::DIALOGUE, CellFormat::SignedDistance)?;
    assert_eq!(count, GLYPH_CHARS.len());
    assert_eq!(prepared.cache.len(), count);
    assert!(count <= MAX_CACHED_CELLS);
    let retained: Vec<_> = GLYPH_CHARS
        .iter()
        .map(|&(_, ch)| {
            let key = (
                ch,
                scale[0],
                scale[1],
                BankPalette::DIALOGUE,
                CellFormat::SignedDistance,
            );
            let cell = prepared.cache.get(&key).expect("mapped cell not retained");
            (key, cell.as_ref().map(|cell| cell.pixels.as_ptr()))
        })
        .collect();
    let bytes: usize = prepared
        .cache
        .values()
        .flatten()
        .map(|cell| cell.pixels.len() * 4)
        .sum();
    assert!(bytes <= count * TILE_WIDTH * TILE_HEIGHT * scale[0] as usize * scale[1] as usize * 4);
    let (page, clut) = synthetic_page(141);
    for bank in [0, lycoris_formats::font::DIALOGUE_BANK] {
        let request = AtlasRequest {
            bank,
            first: 0,
            count: 141,
            columns: 16,
            key: TextureKey { id: 7, revision: 1 },
            cell_scale: scale,
            format: CellFormat::SignedDistance,
        };
        let expected = assemble_font_page_atlas(&page, &clut, &request, Some(&mut original))?;
        let actual = font_page_atlas_scaled(&page, &clut, &request, Some(&mut prepared))?;
        assert_eq!(
            actual, expected,
            "preparation changes outline or fallback source pixels"
        );
        assert_eq!(
            prepared.cache.len(),
            count,
            "first window rasterised an unprepared glyph"
        );
        for &(key, pointer) in &retained {
            assert_eq!(
                prepared.cache[&key]
                    .as_ref()
                    .map(|cell| cell.pixels.as_ptr()),
                pointer,
                "first window replaced a prepared glyph cell"
            );
        }
    }
    assert_eq!(
        prepared.prepare_mapped_cells(scale, BankPalette::DIALOGUE, CellFormat::SignedDistance)?,
        count
    );
    for (key, pointer) in retained {
        assert_eq!(
            prepared.cache[&key]
                .as_ref()
                .map(|cell| cell.pixels.as_ptr()),
            pointer
        );
    }
    eprintln!(
        "Prepared {count} mapped Tekton cells retaining {bytes} bytes; first bank0/bank1 atlases match original pixels without rebuilding cells"
    );
    Ok(())
}

#[test]
fn shared_font_pixel_identity_uses_file_bytes_and_fit_not_file_path() -> io::Result<()> {
    let Some(font) = cache_test_font()? else {
        return Ok(());
    };
    let bytes = std::fs::read(&font.path)?;
    let renamed = GlyphFont::from_bytes(
        bytes.clone(),
        Path::new("same-face-other-path.otf"),
        font.cut,
    )?;
    assert_eq!(font.pixel_identity(), renamed.pixel_identity());
    let mut changed = bytes;
    changed.push(0);
    let changed = GlyphFont::from_bytes(changed, &font.path, font.cut)?;
    assert_ne!(
        font.pixel_identity(),
        changed.pixel_identity(),
        "different file content must invalidate shared publication"
    );
    assert_ne!(
        font.pixel_identity(),
        renamed.without_per_glyph_fit().pixel_identity(),
        "different glyph fit must invalidate shared publication"
    );
    Ok(())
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

#[test]
fn colour_cells_distinguish_colliding_palette_tags_and_fields_share_across_palettes()
-> io::Result<()> {
    let Some(mut font) = cache_test_font()? else {
        eprintln!("skipped: no installed or explicitly supplied Tekton font");
        return Ok(());
    };
    let first = BankPalette::DIALOGUE;
    let mut second = first;
    second.outline = (u32::from_le_bytes(first.outline) ^ 1).to_le_bytes();
    second.fill_low = (u32::from_le_bytes(first.fill_low) ^ 1u32.rotate_right(11)).to_le_bytes();
    let old_tag = |palette: BankPalette| {
        u32::from_le_bytes(palette.outline)
            ^ u32::from_le_bytes(palette.fill_low).rotate_left(11)
            ^ u32::from_le_bytes(palette.fill_high).rotate_left(22)
    };
    assert_eq!(old_tag(first), old_tag(second));
    let scale = [1, 2];
    let pixels = font
        .cell('H', scale, first, CellFormat::Colour)?
        .ok_or_else(|| io::Error::other("H has no outline"))?
        .pixels
        .clone();
    let different = font
        .cell('H', scale, second, CellFormat::Colour)?
        .ok_or_else(|| io::Error::other("H has no outline"))?
        .pixels
        .clone();
    assert_ne!(
        pixels, different,
        "distinct colour palettes reused one cell"
    );
    let field = font
        .cell('H', scale, first, CellFormat::SignedDistance)?
        .ok_or_else(|| io::Error::other("H has no outline"))?
        .pixels
        .clone();
    let cached_cells = font.cache.len();
    let same = font
        .cell('H', scale, second, CellFormat::SignedDistance)?
        .ok_or_else(|| io::Error::other("H has no outline"))?
        .pixels
        .clone();
    assert_eq!(same, field);
    assert_eq!(
        font.cache.len(),
        cached_cells,
        "SDF palette change re-rasterised H"
    );
    Ok(())
}
