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
