use super::*;

#[test]
fn decode_refuses_to_overwrite_its_output() -> Result<(), Box<dyn Error>> {
    let dir = std::env::temp_dir().join("lycoris-rmf-decode-test");
    std::fs::create_dir_all(&dir)?;
    let input = dir.join("input.rmf");
    let output = dir.join("output.json");
    // Fixed header, one packet, an End record.
    let mut bytes = Vec::from(b"RMF1");
    bytes.extend_from_slice(&[0u8; 12]);
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0x1cu32.to_le_bytes());
    bytes.extend_from_slice(&[0u8; 10]);
    // The count word sits at 0x10, before the 0x14 word written above.
    bytes
        .get_mut(0x10..0x14)
        .ok_or("fixture too short")?
        .copy_from_slice(&1u32.to_le_bytes());
    std::fs::write(&input, &bytes)?;
    let _ = std::fs::remove_file(&output);
    let args = || DecodeArgs {
        input: "",
        output: &output,
        game_path: None,
        find_magic: false,
        japanese_layout: false,
        inspect_text: true,
        payload_end: false,
        no_glyph_table: false,
    };
    let path = input.display().to_string();
    decode(DecodeArgs {
        input: &path,
        ..args()
    })?;
    // A second run must refuse rather than replace the first output.
    let second = decode(DecodeArgs {
        input: &path,
        ..args()
    });
    assert!(second.is_err_and(|error| error.to_string().contains("refusing to write")));
    let text = std::fs::read_to_string(&output)?;
    assert!(text.contains("\"version_magic\": \"RMF1\""));
    assert!(text.contains("\"byte_exact_reconstruction\": true"));
    std::fs::remove_file(&output)?;
    std::fs::remove_file(&input)?;
    Ok(())
}
