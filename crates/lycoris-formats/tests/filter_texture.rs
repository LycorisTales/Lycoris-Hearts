use lycoris_formats::filter_texture::Mode;
#[test]
fn targets_follow_mode_and_display_allocation_rounding() -> std::io::Result<()> {
    let display = Mode::try_from(0)?.target([640, 449], 640 * 512 * 2)?;
    assert_eq!(display.dimensions, [640, 449]);
    assert_eq!(display.psm, 2);
    assert_eq!(display.allocation_bytes, 640 * 512 * 2);
    let square = Mode::try_from(1)?.target([0, 0], 0x80000)?;
    let half = Mode::try_from(2)?.target([0, 0], 0x80000)?;
    assert_eq!((square.dimensions, square.psm), ([512, 512], 2));
    assert_eq!((half.dimensions, half.psm), ([512, 256], 0));
    assert_eq!(square.allocation_bytes, half.allocation_bytes);
    assert!(Mode::try_from(3).is_err());
    assert!(Mode::DisplaySize.target([-1, 480], usize::MAX).is_err());
    assert!(Mode::Square512.target([640, 480], 0x7ffff).is_err());
    Ok(())
}
