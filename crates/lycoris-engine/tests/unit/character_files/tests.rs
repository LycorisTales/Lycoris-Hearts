use super::*;

fn file(message: &[u8]) -> Arc<[u8]> {
    let mut bytes = Vec::from(&b"Kods"[..]);
    bytes.extend_from_slice(&2u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(b"EVD\x01");
    bytes.extend_from_slice(message);
    Arc::from(bytes)
}

fn span() -> SourceSpan {
    SourceSpan {
        disk: 1207,
        offset: 24,
        length: 32,
    }
}

#[test]
fn count_wrap_and_wildcard_release_keep_append_traversal() {
    let mut files = CharacterFiles::default();
    let a = CharacterFileKey::action(9, 3);
    let b = CharacterFileKey::action(9, 1);
    let c = CharacterFileKey::action(9, 2);
    files.load_count(a, Some(span()), None, 0x7fff_ffff);
    files.load_count(a, None, None, 1);
    assert_eq!(files.node(a).unwrap().references, 0x8000_0000);
    files.load(b, Some(span()), None);
    files.load(c, Some(span()), None);
    files.release_selection(CharacterFileKey::action(9, 0), u32::MAX);
    assert!(!files.contains(a));
    assert!(
        files.contains(b),
        "native removal loop skips the immediate successor"
    );
    assert!(!files.contains(c));
}

#[test]
fn compressed_file_uses_the_first_block_only() {
    let key = CharacterFileKey::action(9, 2);
    let decoded = file(b"RMF1");
    let mut encoded = Vec::from(&b"SLZ\0"[..]);
    encoded.extend_from_slice(&(decoded.len() as u32).to_le_bytes());
    encoded.extend_from_slice(&(decoded.len() as u32).to_le_bytes());
    encoded.extend_from_slice(&0x7fff_ffffu32.to_le_bytes());
    encoded.extend_from_slice(&decoded);
    let encoded: Arc<[u8]> = Arc::from(encoded);
    let mut files = CharacterFiles::default();
    let incarnation = files
        .load(key, Some(span()), Some(Arc::clone(&encoded)))
        .incarnation()
        .unwrap();
    assert_eq!(
        files.complete(key, incarnation, encoded).unwrap(),
        Completion::Installed
    );
    assert_eq!(
        &*files.action_message_member(key, incarnation).unwrap(),
        b"RMF1"
    );
}

#[test]
fn failed_slz_decode_removes_node_without_reusing_incarnation() {
    let key = CharacterFileKey::action(9, 2);
    let mut files = CharacterFiles::default();
    let malformed: Arc<[u8]> = Arc::from(&b"SLZ\0"[..]);
    let incarnation = files
        .load(key, Some(span()), Some(Arc::clone(&malformed)))
        .incarnation()
        .unwrap();
    assert!(files.complete(key, incarnation, malformed).is_err());
    assert!(!files.contains(key));
    assert_ne!(
        files
            .load(key, Some(span()), Some(file(b"RMF1")))
            .incarnation(),
        Some(incarnation)
    );
}

#[test]
fn algorithm_release_zero_matches_only_list_zero() {
    let mut files = CharacterFiles::default();
    for list in 0..4 {
        files.load(CharacterFileKey::algorithm(7, list), Some(span()), None);
    }
    files.release_selection(CharacterFileKey::algorithm(7, 0), 1);
    assert!(!files.contains(CharacterFileKey::algorithm(7, 0)));
    for list in 1..4 {
        assert!(files.contains(CharacterFileKey::algorithm(7, list)));
    }
}
