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
fn native_count_wrap_and_wildcard_release_keep_append_traversal() {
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
fn shared_pending_node_keeps_message_allocation_until_final_release() {
    let key = CharacterFileKey::action(9, 2);
    let mut files = CharacterFiles::default();
    let first = files.load(key, Some(span()), Some(file(b"RMF1")));
    let incarnation = first.incarnation().unwrap();
    assert_eq!(
        files.load(key, None, None),
        LoadResult::Joined {
            incarnation,
            ready: false,
            references: 2
        }
    );
    let selected = files
        .pending_file(key, incarnation)
        .unwrap()
        .source
        .packed_bytes()
        .unwrap();
    assert_eq!(
        files.complete(key, incarnation, selected).unwrap(),
        Completion::Installed
    );
    let message = files.action_message_member(key, incarnation).unwrap();
    assert_eq!(&*message, b"RMF1");
    let restored = files.clone();
    assert!(Arc::ptr_eq(
        &message,
        &restored.action_message_member(key, incarnation).unwrap()
    ));
    assert_eq!(
        files.release(key, incarnation),
        ReleaseResult::Retained { references: 1 }
    );
    assert!(Arc::ptr_eq(
        &message,
        &files.action_message_member(key, incarnation).unwrap()
    ));
    assert_eq!(files.release(key, incarnation), ReleaseResult::Removed);
    assert!(files.action_message_member(key, incarnation).is_none());
    let next = files
        .load(key, Some(span()), Some(file(b"RMF1")))
        .incarnation()
        .unwrap();
    assert_ne!(next, incarnation);
}

#[test]
fn stale_completion_cannot_resurrect_released_node() {
    let key = CharacterFileKey::action(9, 2);
    let mut files = CharacterFiles::default();
    let incarnation = files.load(key, Some(span()), None).incarnation().unwrap();
    assert_eq!(files.release(key, incarnation), ReleaseResult::Removed);
    assert_eq!(
        files.complete(key, incarnation, file(b"RMF1")).unwrap(),
        Completion::Stale
    );
    assert_eq!(
        files.load(key, None, None),
        LoadResult::Refused(LoadRefusal::MissingSource)
    );
}

#[test]
fn priority_bit_outlives_ordinary_actor_reference() {
    let key = CharacterFileKey::action(9, 2);
    let mut files = CharacterFiles::default();
    let incarnation = files
        .load_count(key, Some(span()), Some(file(b"RMF1")), 0x8000_0000)
        .incarnation()
        .unwrap();
    assert_eq!(
        files.load(key, None, None),
        LoadResult::Joined {
            incarnation,
            ready: false,
            references: 0x8000_0001
        }
    );
    assert_eq!(
        files.release(key, incarnation),
        ReleaseResult::Retained {
            references: 0x8000_0000
        }
    );
    assert_eq!(
        files.release_amount(key, incarnation, 0x8000_0000),
        ReleaseResult::Removed
    );
    assert_eq!(files.status(key, incarnation), FileStatus::Missing);
}

#[test]
fn aliased_kods_slots_share_one_member_allocation() {
    let key = CharacterFileKey::action(9, 2);
    let mut bytes = Vec::from(&b"Kods"[..]);
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(b"RMF1tail");
    let bytes: Arc<[u8]> = Arc::from(bytes);
    let mut files = CharacterFiles::default();
    let incarnation = files
        .load(key, Some(span()), Some(Arc::clone(&bytes)))
        .incarnation()
        .unwrap();
    assert_eq!(
        files.complete(key, incarnation, bytes).unwrap(),
        Completion::Installed
    );
    let first = files.ready_member(key, incarnation, 0).unwrap();
    let alias = files.ready_member(key, incarnation, 1).unwrap();
    assert!(Arc::ptr_eq(&first, &alias));
    assert_eq!(&*alias, b"RMF1");
}

#[test]
fn malformed_optional_kods_members_do_not_drop_ready_file() {
    let key = CharacterFileKey::action(9, 2);
    let mut files = CharacterFiles::default();
    let bytes: Arc<[u8]> = Arc::from(&b"bad"[..]);
    let incarnation = files
        .load(key, Some(span()), Some(Arc::clone(&bytes)))
        .incarnation()
        .unwrap();
    assert_eq!(
        files.complete(key, incarnation, bytes).unwrap(),
        Completion::Installed
    );
    assert_eq!(files.status(key, incarnation), FileStatus::Ready);
    assert!(files.action_message_member(key, incarnation).is_none());
}

#[test]
fn compressed_file_uses_native_first_block_only() {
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
fn packed_malformed_slz_is_loaded_before_later_development_failure() {
    let key = CharacterFileKey::action(9, 2);
    let malformed: Arc<[u8]> = Arc::from(&b"SLZbroken"[..]);
    let mut files = CharacterFiles::default();
    let incarnation = files
        .load(key, Some(span()), Some(Arc::clone(&malformed)))
        .incarnation()
        .unwrap();
    let mut pending_digest = Vec::new();
    files.fold_digest(&mut |word| pending_digest.push(word));
    assert_eq!(
        files
            .complete_loaded(key, incarnation, Arc::from(&b"ignored"[..]))
            .unwrap(),
        Completion::Installed
    );
    assert_eq!(files.status(key, incarnation), FileStatus::Ready);
    assert!(files.pending().next().is_none());
    assert!(files.ready_member(key, incarnation, 1).is_none());
    assert_eq!(files.retained_bytes(), malformed.len());
    let mut loaded_digest = Vec::new();
    files.fold_digest(&mut |word| loaded_digest.push(word));
    assert_ne!(pending_digest, loaded_digest);
    assert_eq!(files.clone(), files);
    assert_eq!(
        files.load(key, None, None),
        LoadResult::Joined {
            incarnation,
            ready: true,
            references: 2,
        }
    );
    assert!(files.develop(key, incarnation).is_err());
    assert_eq!(files.status(key, incarnation), FileStatus::Missing);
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
