use super::*;

fn geometry(
    source: [u32; 4],
    destination: [u32; 4],
    display: [u32; 2],
    filter: BlitFilter,
) -> BlitGeometry {
    BlitGeometry {
        source,
        destination,
        display,
        filter,
        sample_offset: [0., 0.],
        evidence: "synthetic test geometry".to_owned(),
    }
}

fn ramp(width: u32, height: u32) -> io::Result<Rgba8> {
    let mut image = Rgba8::filled(width, height, [0, 0, 0, 255])?;
    for y in 0..height {
        for x in 0..width {
            let value = u8::try_from((x * 7 + y * 3) % 256).unwrap_or(0);
            image.set_pixel(x, y, [value, value / 2, 255 - value, 255])?;
        }
    }
    Ok(image)
}

#[test]
fn a_one_to_one_blit_reproduces_the_source_under_both_filters() -> io::Result<()> {
    // Source and destination the same size: every destination pixel centre
    // maps to a texel centre, so the four-bit fraction is zero and the
    // bilinear result is the point result.
    let source = ramp(16, 8)?;
    for filter in [BlitFilter::Point, BlitFilter::Bilinear] {
        let output = blit(
            &source,
            &geometry([0, 0, 16, 8], [0, 0, 16, 8], [16, 8], filter),
            [0, 0, 0, 255],
        )?;
        for y in 0..8 {
            for x in 0..16 {
                let (Some(left), Some(right)) = (source.pixel(x, y), output.pixel(x, y)) else {
                    return Err(io::Error::other("missing pixel"));
                };
                assert_eq!(
                    [left[0], left[1], left[2], 255],
                    right,
                    "{filter:?} at ({x}, {y})"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn the_console_mapping_covers_the_whole_frame_in_both_display_modes() -> io::Result<()> {
    // 576x416 -> 640x224 and 576x448. Every destination pixel is written and
    // the corners map to the source corners, which is what a full-target
    // stretch means. Hand-checked: at 640 wide the scale is 0.9 source
    // texels a pixel, so pixel 0's centre is at 0.45 and pixel 639's at
    // 575.55, both inside the 576-texel span.
    let source = ramp(576, 416)?;
    for (height, rows) in [(224u32, 224u32), (448, 448)] {
        let map = geometry(
            [0, 0, 576, 416],
            [0, 0, 640, rows],
            [640, height],
            BlitFilter::Point,
        );
        assert_eq!(map.scale(), [0.9, 416.0 / f64::from(rows)]);
        let output = blit(&source, &map, [1, 2, 3, 255])?;
        assert_eq!((output.width(), output.height()), (640, height));
        // No pixel kept the background, so the copy covered the buffer.
        assert!(
            (0..height).all(|y| (0..640).all(|x| output.pixel(x, y) != Some([1, 2, 3, 255]))),
            "the blit left part of the {height}-line display buffer unwritten"
        );
        let corner = source.pixel(0, 0).map(|p| [p[0], p[1], p[2], 255]);
        assert_eq!(output.pixel(0, 0), corner);
        let far = source.pixel(575, 415).map(|p| [p[0], p[1], p[2], 255]);
        assert_eq!(output.pixel(639, height - 1), far);
    }
    Ok(())
}

#[test]
fn a_point_blit_selects_the_texel_the_scale_names() -> io::Result<()> {
    // 4 source texels stretched over 8 destination pixels: pixel centre
    // (x + 0.5) * 0.5 lands in texel x / 2, so each texel is doubled.
    let mut source = Rgba8::filled(4, 1, [0, 0, 0, 255])?;
    for x in 0..4 {
        source.set_pixel(x, 0, [u8::try_from(x * 40).unwrap_or(0), 0, 0, 255])?;
    }
    let output = blit(
        &source,
        &geometry([0, 0, 4, 1], [0, 0, 8, 1], [8, 1], BlitFilter::Point),
        [0, 0, 0, 255],
    )?;
    let reds: Vec<u8> = (0..8)
        .filter_map(|x| output.pixel(x, 0).map(|p| p[0]))
        .collect();
    assert_eq!(reds, vec![0, 0, 40, 40, 80, 80, 120, 120]);
    Ok(())
}

#[test]
fn a_bilinear_blit_blends_on_the_four_bit_fraction_and_clamps_at_the_edge() -> io::Result<()> {
    // Two texels, 0 and 160, stretched over four pixels. Centres land at
    // 0.25, 0.75, 1.25 and 1.75 texels; the GS subtracts half a texel, so
    // the blend coordinates are -0.25, 0.25, 0.75 and 1.25. The first
    // clamps to texel 0 on both taps, and the others give fractions 4/16,
    // 12/16 and 4/16 with the second tap clamped for the last.
    let mut source = Rgba8::filled(2, 1, [0, 0, 0, 255])?;
    source.set_pixel(1, 0, [160, 0, 0, 255])?;
    let output = blit(
        &source,
        &geometry([0, 0, 2, 1], [0, 0, 4, 1], [4, 1], BlitFilter::Bilinear),
        [0, 0, 0, 255],
    )?;
    let reds: Vec<u8> = (0..4)
        .filter_map(|x| output.pixel(x, 0).map(|p| p[0]))
        .collect();
    assert_eq!(reds, vec![0, 40, 120, 160]);
    Ok(())
}

#[test]
fn a_blit_that_does_not_fit_is_refused_rather_than_clipped() -> io::Result<()> {
    let source = ramp(16, 8)?;
    let outside = blit(
        &source,
        &geometry([0, 0, 16, 8], [8, 0, 16, 8], [16, 8], BlitFilter::Point),
        [0; 4],
    );
    assert!(
        outside
            .err()
            .is_some_and(|e| e.to_string().contains("blit_destination_outside_display"))
    );
    let big = blit(
        &source,
        &geometry([0, 0, 32, 8], [0, 0, 32, 8], [32, 8], BlitFilter::Point),
        [0; 4],
    );
    assert!(
        big.err()
            .is_some_and(|e| e.to_string().contains("blit_source_outside_draw_target"))
    );
    let mut nameless = geometry([0, 0, 16, 8], [0, 0, 16, 8], [16, 8], BlitFilter::Point);
    nameless.evidence = "  ".to_owned();
    assert!(
        nameless
            .check()
            .err()
            .is_some_and(|e| e.to_string().contains("blit_evidence_missing"))
    );
    Ok(())
}

#[test]
fn the_grid_places_a_difference_in_exactly_one_cell() -> io::Result<()> {
    // 64x32 split 4x4 gives 16x8 cells. One 16x8 block differs by 30 in red:
    // that cell's MAE is 30/3 = 10 over its 128 pixels, its share of the
    // frame's error is 1, and every other cell is zero.
    let expected = Rgba8::filled(64, 32, [10, 10, 10, 255])?;
    let mut actual = expected.clone();
    for y in 8..16 {
        for x in 32..48 {
            actual.set_pixel(x, y, [40, 10, 10, 255])?;
        }
    }
    let grid = grid_breakdown(&expected, &actual, None, 4, 4)?;
    assert_eq!(grid.cells.len(), 16);
    assert_eq!(grid.total_absolute_error, 128 * 30);
    let hot: Vec<&GridCell> = grid.cells.iter().filter(|cell| cell.mae > 0.).collect();
    assert_eq!(hot.len(), 1);
    let cell = hot.first().ok_or_else(|| io::Error::other("no hot cell"))?;
    assert_eq!((cell.row, cell.column), (1, 2));
    assert_eq!(cell.rect, [32, 8, 16, 8]);
    assert_eq!(cell.measured_pixels, 128);
    assert_eq!(cell.differing_pixels, 128);
    assert_eq!(cell.max_error, 30);
    assert!((cell.mae - 10.0).abs() < 1e-12);
    assert!((cell.error_share - 1.0).abs() < 1e-12);
    assert_eq!(grid.worst(3).len(), 1);
    Ok(())
}

#[test]
fn the_grid_covers_every_pixel_and_counts_masked_ones_in_place() -> io::Result<()> {
    let expected = Rgba8::filled(70, 30, [0, 0, 0, 255])?;
    let mask = Mask::new(
        "a corner",
        vec![MaskRegion {
            name: "corner".to_owned(),
            frame: Some([70, 30]),
            x: 0,
            y: 0,
            width: 10,
            height: 10,
            note: "test".to_owned(),
        }],
    )?;
    let grid = grid_breakdown(&expected, &expected, Some(&mask), 3, 5)?;
    let covered: u64 = grid
        .cells
        .iter()
        .map(|cell| cell.measured_pixels + cell.masked_pixels)
        .sum();
    assert_eq!(covered, 70 * 30);
    assert_eq!(
        grid.cells
            .iter()
            .map(|cell| cell.masked_pixels)
            .sum::<u64>(),
        100
    );
    // The remainder goes to the last row and column: 70 / 5 = 14 exactly,
    // 30 / 3 = 10 exactly, so every cell here is 14x10.
    assert!(
        grid.cells
            .iter()
            .all(|cell| cell.rect[2] == 14 && cell.rect[3] == 10)
    );
    assert!(grid_breakdown(&expected, &expected, None, 0, 4).is_err());
    assert!(grid_breakdown(&expected, &expected, None, 40, 4).is_err());
    Ok(())
}

#[test]
fn excluded_content_finds_the_block_that_differs_and_names_it_as_excluded() -> io::Result<()> {
    let expected = Rgba8::filled(128, 64, [10, 10, 10, 255])?;
    let mut actual = expected.clone();
    for y in 16..48 {
        for x in 32..64 {
            actual.set_pixel(x, y, [200, 10, 10, 255])?;
        }
    }
    let options = ExcludedContentOptions {
        margin: 0,
        ..ExcludedContentOptions::default()
    };
    let estimate = estimate_excluded_regions(&expected, &actual, None, &options)?;
    let regions = estimate.regions;
    assert!(estimate.global.is_empty());
    assert_eq!(regions.len(), 1);
    let region = regions
        .first()
        .ok_or_else(|| io::Error::other("no region"))?;
    assert_eq!(
        (region.x, region.y, region.width, region.height),
        (32, 16, 32, 32)
    );
    assert_eq!(region.frame, Some([128, 64]));
    assert!(region.note.contains("not agreement"));
    let (inside, total) = error_inside(&expected, &actual, None, &regions)?;
    assert_eq!(inside, total);
    assert_eq!(total, 32 * 32 * 190);
    // A single stray pixel is below the block coverage and the minimum
    // component size, so it is not turned into a rectangle.
    let mut speck = expected.clone();
    speck.set_pixel(100, 50, [255, 10, 10, 255])?;
    assert!(
        estimate_excluded_regions(&expected, &speck, None, &options)?
            .regions
            .is_empty()
    );
    Ok(())
}

#[test]
fn a_frame_wide_difference_is_reported_as_global_and_never_excluded() -> io::Result<()> {
    // Everything differs. That is not console-only content: excluding it
    // would turn a picture that disagrees everywhere into a small number,
    // so the component is reported as global and no region is produced.
    let expected = Rgba8::filled(128, 64, [10, 10, 10, 255])?;
    let actual = Rgba8::filled(128, 64, [180, 10, 10, 255])?;
    let estimate =
        estimate_excluded_regions(&expected, &actual, None, &ExcludedContentOptions::default())?;
    assert!(estimate.regions.is_empty());
    assert_eq!(estimate.global.len(), 1);
    assert_eq!(estimate.global.first(), Some(&[0, 0, 128, 64]));
    Ok(())
}
