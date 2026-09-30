use super::*;
#[test]
fn riff_sizes_and_layout() -> io::Result<()> {
    let header = wav_header(1408000)?;
    assert_eq!(&header[4..8], &1408036u32.to_le_bytes());
    assert_eq!(&header[24..28], &48000u32.to_le_bytes());
    assert_eq!(&header[40..44], &1408000u32.to_le_bytes());
    assert!(wav_header(u32::MAX).is_err());
    Ok(())
}
