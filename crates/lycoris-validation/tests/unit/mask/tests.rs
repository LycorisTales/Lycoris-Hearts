use super::*;

fn region(name: &str, frame: Option<[u32; 2]>, rect: [u32; 4]) -> MaskRegion {
    MaskRegion {
        name: name.to_owned(),
        frame,
        x: rect[0],
        y: rect[1],
        width: rect[2],
        height: rect[3],
        note: "test".to_owned(),
    }
}

#[test]
fn a_mask_covers_exactly_its_rectangles() -> io::Result<()> {
    let mask = Mask::new(
        "two rectangles",
        vec![
            region("left", Some([16, 8]), [0, 0, 4, 2]),
            region("right", Some([16, 8]), [12, 6, 4, 2]),
        ],
    )?;
    let coverage = mask.coverage(16, 8)?;
    assert_eq!(coverage.masked_pixels(), 16);
    assert_eq!(coverage.measured_pixels(), 128 - 16);
    assert!(coverage.is_masked(0, 0));
    assert!(coverage.is_masked(3, 1));
    assert!(!coverage.is_masked(4, 1));
    assert!(coverage.is_masked(15, 7));
    assert!(!coverage.is_masked(11, 7));
    // Out of range is not "masked"; it is not part of the image.
    assert!(!coverage.is_masked(16, 0));
    let names: Vec<(&str, u64)> = coverage
        .regions()
        .iter()
        .map(|row| (row.name.as_str(), row.pixels))
        .collect();
    assert_eq!(names, vec![("left", 8), ("right", 8)]);
    Ok(())
}

#[test]
fn overlapping_regions_count_once_in_the_total() -> io::Result<()> {
    let mask = Mask::new(
        "overlap",
        vec![
            region("a", Some([8, 8]), [0, 0, 4, 4]),
            region("b", Some([8, 8]), [2, 2, 4, 4]),
        ],
    )?;
    let coverage = mask.coverage(8, 8)?;
    // 16 + 16 rectangle pixels, 4 of them shared: 28 distinct.
    assert_eq!(coverage.masked_pixels(), 28);
    assert_eq!(
        coverage.regions().iter().map(|row| row.pixels).sum::<u64>(),
        32
    );
    Ok(())
}

#[test]
fn a_region_is_only_applied_to_the_size_it_was_measured_on() -> io::Result<()> {
    let mask = Mask::new(
        "two sizes",
        vec![
            region("half", Some([640, 224]), [0, 0, 10, 5]),
            region("full", Some([640, 448]), [0, 0, 10, 10]),
            region("any", None, [100, 0, 2, 2]),
        ],
    )?;
    assert_eq!(mask.applicable(640, 224).len(), 2);
    assert_eq!(mask.applicable(640, 448).len(), 2);
    assert_eq!(mask.coverage(640, 224)?.masked_pixels(), 50 + 4);
    assert_eq!(mask.coverage(640, 448)?.masked_pixels(), 100 + 4);
    assert_eq!(mask.frame_sizes(), vec![[640, 224], [640, 448]]);
    Ok(())
}

#[test]
fn a_mask_with_nothing_measured_for_the_image_is_refused() -> io::Result<()> {
    let mask = Mask::new(
        "only 640x224",
        vec![region("a", Some([640, 224]), [0, 0, 4, 4])],
    )?;
    let error = mask
        .coverage(640, 448)
        .err()
        .ok_or_else(|| io::Error::other("a mask measured elsewhere must be refused"))?;
    assert!(error.to_string().contains("mask_not_measured_for_size"));
    Ok(())
}

#[test]
fn malformed_masks_fail_by_name() -> io::Result<()> {
    assert!(Mask::new("empty", Vec::new()).is_err());
    assert!(Mask::new("zero", vec![region("z", None, [0, 0, 0, 4])]).is_err());
    let outside = Mask::new("outside", vec![region("o", Some([8, 8]), [6, 0, 4, 4])]);
    let error = outside
        .err()
        .ok_or_else(|| io::Error::other("a region outside its frame must be refused"))?;
    assert!(error.to_string().contains("mask_region_outside_frame"));
    let everything = Mask::new("all", vec![region("a", Some([4, 4]), [0, 0, 4, 4])])?;
    assert!(
        everything
            .coverage(4, 4)
            .err()
            .is_some_and(|error| error.to_string().contains("mask_excludes_everything"))
    );
    assert!(Mask::parse(b"not json").is_err());
    Ok(())
}

#[test]
fn a_mask_round_trips_through_json() -> io::Result<()> {
    let mask = Mask::new(
        "round trip",
        vec![region("a", Some([64, 32]), [1, 2, 3, 4])],
    )?;
    let json = serde_json::to_vec_pretty(&mask).map_err(io::Error::other)?;
    assert_eq!(Mask::parse(&json)?, mask);
    Ok(())
}
