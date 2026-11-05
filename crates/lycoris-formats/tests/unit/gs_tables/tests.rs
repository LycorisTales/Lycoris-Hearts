use super::{page_offset_4, page_offset_8, page_offset_16, page_offset_32};
use lycoris_core::digest::Digest;

fn check_page(
    width: usize,
    height: usize,
    expected: &str,
    offset: impl Fn(usize, usize) -> usize,
) -> std::io::Result<()> {
    let mut seen = vec![false; width * height];
    let mut fingerprint = Digest::new();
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
    // Digest of row-major offsets serialized as little-endian u32 values.
    // Expected fingerprints were calculated from the pinned upstream
    // CPixelIndexor implementation, independently of these Rust functions.
    check_page(
        64,
        32,
        "5a0dec69d547ab45000000000000000000000000000000000000000000000000",
        page_offset_32,
    )?;
    check_page(
        64,
        64,
        "4438003f964264d2000000000000000000000000000000000000000000000000",
        |x, y| page_offset_16(false, x, y),
    )?;
    check_page(
        64,
        64,
        "472fe36eff5c06bc000000000000000000000000000000000000000000000000",
        |x, y| page_offset_16(true, x, y),
    )?;
    check_page(
        128,
        64,
        "0aded0ba8ee1f607000000000000000000000000000000000000000000000000",
        page_offset_8,
    )?;
    check_page(
        128,
        128,
        "49d08c2be5db5db3000000000000000000000000000000000000000000000000",
        page_offset_4,
    )
}
