use super::*;
use crate::mask::MaskRegion;

fn gradient(width: u32, height: u32, offset: u8) -> io::Result<Rgba8> {
    let mut image = Rgba8::filled(width, height, [0, 0, 0, 255])?;
    for y in 0..height {
        for x in 0..width {
            let value = u8::try_from((x + y) % 256)
                .unwrap_or(0)
                .wrapping_add(offset);
            image.set_pixel(x, y, [value, value, value, 255])?;
        }
    }
    Ok(image)
}

#[test]
fn identical_images_report_zero_everywhere() -> io::Result<()> {
    let image = gradient(64, 64, 0)?;
    let report = compare(&image, &image)?;
    assert!(report.identical);
    assert_eq!(report.mae, 0.0);
    assert_eq!(report.p99, 0);
    assert_eq!(report.max_error, 0);
    assert_eq!(report.differing_pixels, 0);
    assert_eq!(report.pixels, 4096);
    assert_eq!(report.expected_pixels_sha256, report.actual_pixels_sha256);
    for count in &report.pixels_over {
        assert_eq!(count.pixels, 0);
    }
    Ok(())
}

#[test]
fn single_pixel_delta_has_hand_computable_metrics() -> io::Result<()> {
    // 100x100 = 10,000 pixels, 30,000 RGB samples. One pixel's red channel
    // moves by 10: MAE = 10 / 30000, max = 10, and 29,999 of 30,000 samples
    // are zero so the 99th percentile is still 0.
    let expected = Rgba8::filled(100, 100, [40, 40, 40, 255])?;
    let mut actual = expected.clone();
    actual.set_pixel(7, 9, [50, 40, 40, 255])?;
    let report = compare(&expected, &actual)?;
    assert!(!report.identical);
    assert_eq!(report.differing_pixels, 1);
    assert_eq!(report.max_error, 10);
    assert_eq!(report.p99, 0);
    assert!((report.mae - 10.0 / 30000.0).abs() < 1e-12);
    let red = report
        .channels
        .first()
        .ok_or_else(|| io::Error::other("missing red channel row"))?;
    assert_eq!(red.channel, "r");
    assert_eq!(red.max, 10);
    assert_eq!(red.differing_pixels, 1);
    assert!((red.mae - 10.0 / 10000.0).abs() < 1e-12);
    // Alpha is unchanged, so its row is all zero rather than absent.
    let alpha = report
        .channels
        .get(3)
        .ok_or_else(|| io::Error::other("missing alpha channel row"))?;
    assert_eq!(alpha.channel, "a");
    assert_eq!(alpha.max, 0);
    let over_zero = report
        .pixels_over
        .first()
        .ok_or_else(|| io::Error::other("missing threshold row"))?;
    assert_eq!(over_zero.over, 0);
    assert_eq!(over_zero.pixels, 1);
    Ok(())
}

#[test]
fn uniform_gradient_offset_moves_every_sample_together() -> io::Result<()> {
    // Every RGB sample differs by exactly 1, so MAE, p99 and max are all 1
    // and every pixel is over threshold 0 but none over threshold 1.
    let expected = gradient(32, 32, 0)?;
    let actual = gradient(32, 32, 1)?;
    let report = compare(&expected, &actual)?;
    assert_eq!(report.mae, 1.0);
    assert_eq!(report.p99, 1);
    assert_eq!(report.max_error, 1);
    assert_eq!(report.differing_pixels, 1024);
    let counts: Vec<(u8, u64)> = report
        .pixels_over
        .iter()
        .map(|row| (row.over, row.pixels))
        .collect();
    assert_eq!(counts.first(), Some(&(0u8, 1024u64)));
    assert_eq!(counts.get(1), Some(&(1u8, 0u64)));
    Ok(())
}

#[test]
fn a_channel_spike_dominates_max_without_moving_the_percentile() -> io::Result<()> {
    // 50 of 10,000 pixels take a full-scale blue spike. 150 of 30,000 RGB
    // samples are 255 — 0.5% — so the 99th percentile stays 0 while max is
    // 255. This is exactly the case a mean-only comparator would hide.
    let expected = Rgba8::filled(100, 100, [0, 0, 0, 255])?;
    let mut actual = expected.clone();
    for x in 0..50 {
        actual.set_pixel(x, 0, [0, 0, 255, 255])?;
    }
    let report = compare(&expected, &actual)?;
    assert_eq!(report.max_error, 255);
    assert_eq!(report.p99, 0);
    assert_eq!(report.differing_pixels, 50);
    assert!((report.mae - (50.0 * 255.0) / 30000.0).abs() < 1e-12);
    // 400 spiking pixels put 400 of the 30,000 RGB samples — 1.33% — at
    // 255, which is over 1% and therefore does move the percentile.
    let mut wider = expected.clone();
    for index in 0..400u32 {
        wider.set_pixel(index % 100, index / 100, [0, 0, 255, 255])?;
    }
    let widened = compare(&expected, &wider)?;
    assert_eq!(widened.p99, 255);
    Ok(())
}

#[test]
fn heatmap_separates_in_tolerance_from_over_tolerance() -> io::Result<()> {
    let expected = Rgba8::filled(4, 1, [10, 10, 10, 255])?;
    let mut actual = expected.clone();
    actual.set_pixel(1, 0, [12, 10, 10, 255])?;
    actual.set_pixel(2, 0, [13, 10, 10, 255])?;
    actual.set_pixel(3, 0, [200, 10, 10, 255])?;
    let map = heatmap(&expected, &actual, 2)?;
    assert_eq!(map.pixel(0, 0), Some([0, 0, 0, 255]));
    assert_eq!(map.pixel(1, 0), Some([0, 0, 64 + 96, 255]));
    assert_eq!(map.pixel(2, 0), Some([96 + 8, 0, 0, 255]));
    assert_eq!(map.pixel(3, 0), Some([255, 0, 0, 255]));
    Ok(())
}

fn rect(name: &str, frame: [u32; 2], x: u32, y: u32, width: u32, height: u32) -> MaskRegion {
    MaskRegion {
        name: name.to_owned(),
        frame: Some(frame),
        x,
        y,
        width,
        height,
        note: "synthetic".to_owned(),
    }
}

#[test]
fn a_mask_removes_its_pixels_from_every_metric_and_counts_them() -> io::Result<()> {
    // 100x100. A 10x10 corner differs by 200 in red; nothing else differs.
    // Unmasked: 100 differing pixels and MAE = 100 * 200 / 30000.
    // Masked: the whole difference is inside the rectangle, so the metrics
    // are zero over the 9,900 measured pixels while the count stays visible.
    let expected = Rgba8::filled(100, 100, [10, 20, 30, 255])?;
    let mut actual = expected.clone();
    for y in 0..10 {
        for x in 0..10 {
            actual.set_pixel(x, y, [210, 20, 30, 255])?;
        }
    }
    let plain = compare(&expected, &actual)?;
    assert_eq!(plain.differing_pixels, 100);
    assert_eq!(plain.masked_pixels, 0);
    assert!(plain.mask_regions.is_empty());
    assert!((plain.mae - (100.0 * 200.0) / 30000.0).abs() < 1e-12);

    let mask = Mask::new(
        "the differing corner",
        vec![rect("corner", [100, 100], 0, 0, 10, 10)],
    )?;
    let masked = compare_with_mask(&expected, &actual, &mask)?;
    assert_eq!(masked.masked_pixels, 100);
    assert_eq!(masked.pixels, 10_000);
    assert_eq!(masked.differing_pixels, 0);
    assert_eq!(masked.mae, 0.0);
    assert_eq!(masked.max_error, 0);
    assert!(masked.identical);
    assert_eq!(masked.mask_note.as_deref(), Some("the differing corner"));
    assert_eq!(
        masked
            .mask_regions
            .iter()
            .map(|row| (row.name.as_str(), row.pixels))
            .collect::<Vec<_>>(),
        vec![("corner", 100)]
    );
    // Per-channel differing counts are over the measured pixels too.
    for channel in &masked.channels {
        assert_eq!(channel.differing_pixels, 0);
    }
    Ok(())
}

#[test]
fn masked_metrics_use_the_measured_pixel_count_as_their_denominator() -> io::Result<()> {
    // 10x10 = 100 pixels. A 10x4 band is masked, leaving 60 measured. Every
    // measured pixel's red differs by 3, so MAE over the pooled RGB samples
    // is 60 * 3 / (60 * 3) = 1.0 and p99 and max are 3.
    let expected = Rgba8::filled(10, 10, [0, 0, 0, 255])?;
    let mut actual = expected.clone();
    for y in 4..10 {
        for x in 0..10 {
            actual.set_pixel(x, y, [3, 0, 0, 255])?;
        }
    }
    let mask = Mask::new("top band", vec![rect("band", [10, 10], 0, 0, 10, 4)])?;
    let report = compare_with_mask(&expected, &actual, &mask)?;
    assert_eq!(report.masked_pixels, 40);
    assert_eq!(report.differing_pixels, 60);
    assert!((report.mae - 1.0).abs() < 1e-12);
    assert_eq!(report.p99, 3);
    assert_eq!(report.max_error, 3);
    let red = report
        .channels
        .first()
        .ok_or_else(|| io::Error::other("missing red channel row"))?;
    assert!((red.mae - 3.0).abs() < 1e-12);
    assert_eq!(red.differing_pixels, 60);
    let over_two = report
        .pixels_over
        .iter()
        .find(|row| row.over == 2)
        .ok_or_else(|| io::Error::other("missing threshold row"))?;
    assert_eq!(over_two.pixels, 60);
    Ok(())
}

#[test]
fn a_mask_measured_for_another_size_is_refused_rather_than_scaled() -> io::Result<()> {
    let expected = Rgba8::filled(640, 224, [0, 0, 0, 255])?;
    let mask = Mask::new(
        "measured on the progressive frame",
        vec![rect("hud", [640, 448], 0, 0, 32, 32)],
    )?;
    let error = compare_with_mask(&expected, &expected, &mask)
        .err()
        .ok_or_else(|| io::Error::other("a mask for another size must be refused"))?;
    assert!(error.to_string().contains("mask_not_measured_for_size"));
    Ok(())
}

#[test]
fn a_report_written_before_masks_still_loads() -> io::Result<()> {
    // The three mask fields default, so an older gate report keeps loading
    // and reads as what it was: a comparison over every pixel.
    let legacy = serde_json::json!({
        "schema": COMPARISON_SCHEMA,
        "width": 2, "height": 2, "pixels": 4,
        "metric_channels": "rgb",
        "mae": 0.0, "p99": 0, "max_error": 0, "differing_pixels": 0,
        "pixels_over": [], "channels": [], "identical": true,
        "expected_pixels_sha256": "a", "actual_pixels_sha256": "a",
        "expected_path": null, "actual_path": null,
    });
    let report: ComparisonReport = serde_json::from_value(legacy).map_err(io::Error::other)?;
    assert_eq!(report.masked_pixels, 0);
    assert!(report.mask_regions.is_empty());
    assert_eq!(report.mask_note, None);
    Ok(())
}

#[test]
fn png_round_trip_preserves_every_byte() -> io::Result<()> {
    let image = gradient(23, 17, 5)?;
    let decoded = Rgba8::decode(&image.encode()?)?;
    assert_eq!(decoded, image);
    assert_eq!(decoded.pixels_sha256(), image.pixels_sha256());
    Ok(())
}

#[test]
fn mismatched_sizes_are_refused_rather_than_resampled() -> io::Result<()> {
    let small = Rgba8::filled(4, 4, [0, 0, 0, 255])?;
    let large = Rgba8::filled(8, 4, [0, 0, 0, 255])?;
    let error = compare(&small, &large)
        .err()
        .ok_or_else(|| io::Error::other("a size mismatch must be refused"))?;
    assert!(error.to_string().contains("image_size_mismatch"));
    assert!(heatmap(&small, &large, 2).is_err());
    Ok(())
}

#[test]
fn malformed_and_empty_inputs_fail_by_name() -> io::Result<()> {
    assert!(Rgba8::new(2, 2, vec![0; 8]).is_err());
    assert!(Rgba8::filled(0, 4, [0; 4]).is_err());
    assert!(Rgba8::decode(b"not a png at all").is_err());
    assert!(Rgba8::decode(&[]).is_err());
    Ok(())
}
