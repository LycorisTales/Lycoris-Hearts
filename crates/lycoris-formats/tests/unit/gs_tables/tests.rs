use super::{page_offset_4, page_offset_8, page_offset_16, page_offset_32};
use lycoris_core::sha256::Sha256;

fn check_page(
    width: usize,
    height: usize,
    expected: &str,
    offset: impl Fn(usize, usize) -> usize,
) -> std::io::Result<()> {
    let mut seen = vec![false; width * height];
    let mut fingerprint = Sha256::new();
    for y in 0..height {
        for x in 0..width {
            let at = offset(x, y);
            assert!(at < seen.len(), "pixel {x},{y} leaves its page");
            assert!(!seen[at], "pixel {x},{y} aliases another pixel");
            seen[at] = true;
            assert_eq!(offset(x + width, y + height), at);
            let value = u32::try_from(at).map_err(std::io::Error::other)?;
            fingerprint.update(&value.to_le_bytes());
        }
    }
    assert!(seen.iter().all(|present| *present));
    assert_eq!(fingerprint.finish_hex(), expected);
    Ok(())
}

#[test]
fn every_page_coordinate_matches_the_pinned_play_reference() -> std::io::Result<()> {
    // SHA-256 of row-major offsets serialized as little-endian u32 values.
    // Expected fingerprints were calculated from the pinned upstream
    // CPixelIndexor implementation, independently of these Rust functions.
    check_page(
        64,
        32,
        "6eec4a69b7b662b1d31d1b36c5555d6d3db05b1d950eda92ccee04fb6180c3f1",
        page_offset_32,
    )?;
    check_page(
        64,
        64,
        "bc73c6b79995b06e20a66ee4058f967c5edd47a48b818a9f7219513660d5a11a",
        |x, y| page_offset_16(false, x, y),
    )?;
    check_page(
        64,
        64,
        "a81f9a79eb61bdb3b44cf45ad1afa58f63d04012b5ea34e8e362e4f600cdedcd",
        |x, y| page_offset_16(true, x, y),
    )?;
    check_page(
        128,
        64,
        "1f7b6e33d190dfc1a80b79f29ed2f7cd07a70f261044e2e2123cb300c36f90c1",
        page_offset_8,
    )?;
    check_page(
        128,
        128,
        "7aa015d000d37e70df43daa6daf1837de9c869d6ad22e52d4bdd82ca28f71d96",
        page_offset_4,
    )
}
