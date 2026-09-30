use super::*;

#[test]
fn immutable_digest_is_content_sensitive_across_mutation_replacement_and_restore() {
    let mut cache = ImmutableDigestCache::default();
    let mut source: Arc<[u8]> = Arc::from(&b"native animation bytes"[..]);
    let original = cache.digest(&source);
    assert_eq!(original, cache.digest(&source));
    let saved = source.clone();
    Arc::make_mut(&mut source)[4] ^= 1;
    assert_ne!(original, cache.digest(&source));
    assert_eq!(original, cache.digest(&saved));
    let replacement: Arc<[u8]> = Arc::from(saved.as_ref());
    assert!(!Arc::ptr_eq(&replacement, &saved));
    assert_eq!(original, cache.digest(&replacement));
    let mut unique: Arc<[u8]> = Arc::from(&b"unique"[..]);
    let before = cache.digest(&unique);
    assert!(
        Arc::get_mut(&mut unique).is_none(),
        "weak cache guards in-place mutation"
    );
    Arc::make_mut(&mut unique)[0] ^= 1;
    assert_ne!(before, cache.digest(&unique));
}

#[test]
fn immutable_digest_does_not_keep_dead_source_bytes_or_unbounded_rows() {
    let mut cache = ImmutableDigestCache::default();
    for n in 0..MAX_ENTRIES + 20 {
        let source: Arc<[u8]> = Arc::from(n.to_le_bytes().as_slice());
        let weak = Arc::downgrade(&source);
        cache.digest(&source);
        drop(source);
        assert!(weak.upgrade().is_none());
        assert!(cache.entries.len() <= MAX_ENTRIES);
    }
}
