use super::*;

fn header(field_04: u32, kind_3c: u8, flags_54: u16) -> TransparencyHeader {
    TransparencyHeader {
        field_04,
        kind_3c,
        flags_54,
    }
}

#[test]
fn ordinary_geometry_lands_in_the_unsorted_bucket() -> io::Result<()> {
    // body+0x04 zero: painted first, in list order.
    let inputs = BucketInputs {
        header: Some(header(0, 0, 0)),
        ..BucketInputs::default()
    };
    assert_eq!(assign(inputs)?, UNSORTED_DEFAULT);
    // No FPS body at all takes the same branch.
    assert_eq!(assign(BucketInputs::default())?, UNSORTED_DEFAULT);
    Ok(())
}

#[test]
fn header_fields_select_buckets_two_and_the_layer_table() -> io::Result<()> {
    let sorted = BucketInputs {
        header: Some(header(1, 0, 0)),
        ..BucketInputs::default()
    };
    assert_eq!(assign(sorted)?, OPAQUE_DEFAULT);
    for (kind, bucket) in [(2u8, 1u8), (3, 3), (4, 6), (5, 8), (6, 11)] {
        let inputs = BucketInputs {
            header: Some(header(1, kind, 0)),
            ..BucketInputs::default()
        };
        assert_eq!(assign(inputs)?, bucket, "header kind {kind}");
        assert_eq!(layer_select(kind), Some(bucket));
    }
    // 0 and 1 are outside the table and keep bucket 2.
    assert_eq!(layer_select(0), None);
    assert_eq!(layer_select(1), None);
    Ok(())
}

#[test]
fn special_texture_and_forced_transparent_override_the_header() -> io::Result<()> {
    let special = BucketInputs {
        header: Some(header(1, 6, 1)),
        ..BucketInputs::default()
    };
    assert_eq!(assign(special)?, SPECIAL_TEXTURE);
    let forced = BucketInputs {
        forced_transparent: true,
        header: Some(header(1, 6, 1)),
        ..BucketInputs::default()
    };
    assert_eq!(assign(forced)?, BLENDED_DEFAULT);
    Ok(())
}

#[test]
fn screen_lock_wins_over_every_transparency_branch() -> io::Result<()> {
    let inputs = BucketInputs {
        screen_locked: true,
        forced_transparent: true,
        runtime_layer: true,
        header: Some(header(1, 6, 1)),
        ..BucketInputs::default()
    };
    assert_eq!(assign(inputs)?, SCREEN_LOCKED);
    assert!(!is_sorted(SCREEN_LOCKED));
    Ok(())
}

#[test]
fn extend_transparent_only_moves_the_unsorted_base() -> io::Result<()> {
    let faded = BucketInputs {
        extend_transparent: true,
        header: Some(header(0, 0, 0)),
        ..BucketInputs::default()
    };
    assert_eq!(assign(faded)?, OPAQUE_DEFAULT);
    // A header that already selects a layer is untouched by the base.
    let layered = BucketInputs {
        extend_transparent: true,
        header: Some(header(1, 2, 0)),
        ..BucketInputs::default()
    };
    assert_eq!(assign(layered)?, 1);
    assert!(extend_transparent_for(0.5)?);
    assert!(!extend_transparent_for(1.0)?);
    assert!(!extend_transparent_for(2.0)?);
    Ok(())
}

#[test]
fn runtime_layer_bit_selects_bucket_ten() -> io::Result<()> {
    let inputs = BucketInputs {
        runtime_layer: true,
        header: Some(header(1, 2, 1)),
        ..BucketInputs::default()
    };
    assert_eq!(assign(inputs)?, RUNTIME_LAYER);
    Ok(())
}

#[test]
fn sorted_bucket_set_matches_the_five_quicksort_calls() -> io::Result<()> {
    let sorted: Vec<u8> = (0..BUCKET_COUNT).filter(|&b| is_sorted(b)).collect();
    assert_eq!(sorted, vec![2, 3, 5, 7, 10]);
    // Manager array base +0x43A8 + 4*bucket, the five addresses observed.
    for (bucket, address) in SORTED_BUCKETS
        .into_iter()
        .zip([0x43b0u32, 0x43b4, 0x43bc, 0x43c4, 0x43d0])
    {
        assert_eq!(0x43a8 + 4 * u32::from(bucket), address);
    }
    Ok(())
}
