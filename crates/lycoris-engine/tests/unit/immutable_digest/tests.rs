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
