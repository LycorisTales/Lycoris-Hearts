use lycoris_formats::dnal;

fn grid(stride: i32, rows: i32, samples: &[i16], padding: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    for word in [50, 60, stride, rows, -100, -200, 300, 400] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes.extend(std::iter::repeat_n(0xabu8, padding));
    bytes
}

#[test]
fn header_words_and_padding_survive_and_samples_index_by_stride() -> std::io::Result<()> {
    let samples = [0i16, 1, 2, 3, 4, dnal::NO_SAMPLE];
    let bytes = grid(3, 2, &samples, 10);
    let parsed = dnal::parse(&bytes, 64)?;
    assert_eq!((parsed.cell_x, parsed.cell_z), (50, 60));
    assert_eq!((parsed.stride, parsed.rows), (3, 2));
    assert_eq!(
        (parsed.min_x, parsed.min_z, parsed.max_x, parsed.max_z),
        (-100, -200, 300, 400)
    );
    assert_eq!(parsed.sample_count(), 6);
    assert_eq!(parsed.sample(0, 0).ok(), Some(0));
    assert_eq!(parsed.sample(2, 1).ok(), Some(dnal::NO_SAMPLE));
    // The row count is not a bound on columns; the stride is.
    assert!(parsed.sample(3, 0).is_err());
    assert!(parsed.sample(0, 2).is_err());
    assert_eq!(parsed.trailing, &[0xab; 10][..]);
    Ok(())
}

#[test]
fn rejects_short_payloads_negative_counts_and_budget() -> std::io::Result<()> {
    let bytes = grid(3, 2, &[0; 6], 0);
    for end in 0..bytes.len() {
        let short = dnal::parse(&bytes[..end], 64);
        assert!(short.is_err(), "accepted {end} bytes");
        assert_eq!(
            short.err().map(|error| error.kind()),
            Some(std::io::ErrorKind::InvalidData)
        );
    }
    assert!(dnal::parse(&bytes, 5).is_err());
    assert!(dnal::parse(&grid(-1, 2, &[], 0), 64).is_err());
    assert!(dnal::parse(&grid(2, -1, &[], 0), 64).is_err());
    // A grid whose declared extent cannot fit in the payload is rejected, not
    // truncated to what is there.
    assert!(dnal::parse(&grid(1000, 1000, &[0; 4], 0), 4_000_000).is_err());
    Ok(())
}
