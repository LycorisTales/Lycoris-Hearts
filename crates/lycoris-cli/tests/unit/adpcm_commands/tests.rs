use super::*;

#[test]
fn mono_riff_sizes_and_rate_fields() -> io::Result<()> {
    let header = wav_header(93212 * 2, 24000)?;
    assert_eq!(&header[4..8], &(93212u32 * 2 + 36).to_le_bytes());
    assert_eq!(&header[22..24], &1u16.to_le_bytes());
    assert_eq!(&header[24..28], &24000u32.to_le_bytes());
    assert_eq!(&header[28..32], &48000u32.to_le_bytes());
    assert_eq!(&header[32..34], &2u16.to_le_bytes());
    assert_eq!(&header[40..44], &(93212u32 * 2).to_le_bytes());
    assert!(wav_header(u32::MAX, 24000).is_err());
    Ok(())
}

#[test]
fn header_policy_maps_to_the_shared_decoder_modes() -> io::Result<()> {
    assert_eq!(Mode::from(HeaderPolicy::Strict), Mode::Strict);
    assert_eq!(Mode::from(HeaderPolicy::Hardware), Mode::Hardware);
    assert_eq!(Mode::from(HeaderPolicy::Legacy), Mode::LegacyReference);
    Ok(())
}
