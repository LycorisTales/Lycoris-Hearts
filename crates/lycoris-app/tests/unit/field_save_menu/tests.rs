use super::*;

#[test]
fn saved_row_reads_the_map_from_the_save_image() -> io::Result<()> {
    let mut config = ConfigState::cleared()?;
    config.set_field_map_and_stand(495, 3);
    let at = lycoris_formats::save::CONFIG_OFFSET;
    let mut image = vec![0u8; at + CONFIG_BYTES];
    image[at..].copy_from_slice(config.bytes());
    assert_eq!(saved_field_map(&image), 495);
    assert_eq!(saved_field_map(&image[..at + 16]), 0);
    Ok(())
}
