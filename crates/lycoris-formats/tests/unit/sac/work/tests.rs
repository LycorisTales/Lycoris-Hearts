use super::*;

#[test]
fn cached_ring_hash_preserves_clones_and_independently_imported_bytes() {
    let mut ring: Arc<[u8]> = (0..RING_BYTES).map(|i| (i % 251) as u8).collect();
    let original = hash(&ring);
    assert_eq!(ring_digest(&ring), original);
    let retained = Arc::clone(&ring);
    let imported: Arc<[u8]> = ring.to_vec().into();
    assert!(!Arc::ptr_eq(&ring, &imported));
    assert_eq!(ring_digest(&imported), original);

    Arc::make_mut(&mut ring)[RING_BYTES - 1] ^= 0xff;
    assert_ne!(ring_digest(&ring), original);
    assert_eq!(ring_digest(&ring), hash(&ring));
    assert_eq!(ring_digest(&retained), original);
    assert_eq!(ring_digest(&imported), original);
}

#[test]
fn cached_ring_hash_revalidates_exclusive_mutation_and_bounds_retention() {
    let mut ring: Arc<[u8]> = vec![0x35; RING_BYTES].into();
    let original = ring_digest(&ring);
    assert_eq!(Arc::strong_count(&ring), 1);
    Arc::make_mut(&mut ring)[0] = 0xab;
    assert_eq!(ring_digest(&ring), hash(&ring));
    assert_ne!(ring_digest(&ring), original);

    let rings: Vec<Arc<[u8]>> = (0..12).map(|byte| vec![byte; RING_BYTES].into()).collect();
    for ring in rings.iter().chain(rings.iter().rev()) {
        assert_eq!(ring_digest(ring), hash(ring));
        RING_DIGESTS.with_borrow(|entries| assert!(entries.len() <= 4));
    }
}
