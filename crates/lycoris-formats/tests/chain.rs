use lycoris_formats::chain::segments;
fn block(tag: &[u8; 4], data: &[u8], previous: u32, next: u32) -> Vec<u8> {
    let mut out = tag.to_vec();
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&previous.to_le_bytes());
    out.extend_from_slice(&next.to_le_bytes());
    out.extend_from_slice(data);
    out
}
#[test]
fn follows_relative_links_preserving_prefixes_unknown_tags_and_padding() -> std::io::Result<()> {
    let mut bytes = block(b"NDNC", b"abc", 0, 32);
    bytes.resize(32, 0xcd);
    bytes.extend(block(b"NEW!", b"d", 19, 17));
    bytes.extend(block(b"FPS\0", b"ef", 17, 0));
    bytes.extend_from_slice(b"padding");
    let list = segments(&bytes, 3)?;
    assert_eq!(
        list.iter().map(|s| s.offset).collect::<Vec<_>>(),
        [0, 32, 49]
    );
    assert_eq!(list[1].magic, *b"NEW!");
    assert_eq!(list[2].payload(), b"ef");
    assert_eq!(list[1].previous_size, 19);
    assert!(segments(&bytes, 2).is_err());
    Ok(())
}
#[test]
fn rejects_truncation_overlap_missing_target_and_budget() {
    assert!(segments(&[], 10).is_err());
    assert!(segments(&block(b"FPS\0", b"abc", 0, 1), 10).is_err());
    assert!(segments(&block(b"FPS\0", b"abc", 0, 19), 10).is_err());
    assert!(segments(&block(b"FPS\0", b"", 0, 0), 0).is_err());
    let mut bytes = block(b"FPS\0", b"abc", 0, 0);
    bytes.pop();
    assert!(segments(&bytes, 10).is_err());
}
