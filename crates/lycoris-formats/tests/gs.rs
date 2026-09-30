use lycoris_formats::gs::Layout;
#[test]
fn reference_coordinates_distinguish_word_byte_and_nibble_layouts() -> std::io::Result<()> {
    assert_eq!(Layout::Psmct32.address(8, 0, 1)?, 64);
    assert_eq!(Layout::Psmct32.address(0, 1, 1)?, 2);
    assert_eq!(Layout::Psmt8.address(0, 2, 1)?, 33);
    assert_eq!(Layout::Psmt8.address(16, 0, 1)?, 256);
    assert_eq!(Layout::Psmt4.address(0, 2, 1)?, 65);
    assert_eq!(Layout::Psmt4.address(16, 0, 1)?, 4);
    assert_eq!(Layout::Psmt4.address(32, 0, 1)?, 1024);
    Ok(())
}
#[test]
fn every_page_address_is_unique_and_page_stride_is_explicit() -> std::io::Result<()> {
    for (layout, w, h) in [
        (Layout::Psmct32, 64, 32),
        (Layout::Psmt8, 128, 64),
        (Layout::Psmt4, 128, 128),
    ] {
        let mut seen = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let at = layout.address(x, y, 1)?;
                assert!(at < w * h);
                assert!(!seen[at]);
                seen[at] = true;
                assert_eq!(layout.address(x + w, y, 2)?, at + w * h);
                assert_eq!(layout.address(x, y + h, 2)?, at + 2 * w * h);
            }
        }
        assert!(seen.iter().all(|v| *v));
        assert_eq!(layout.address(w, 0, 1)?, w * h);
        assert_eq!(layout.address(0, h, 0)?, 0);
        assert!(layout.address(0, usize::MAX, usize::MAX).is_err());
    }
    Ok(())
}
