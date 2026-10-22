use super::*;
use crate::mask::MaskRegion;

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
