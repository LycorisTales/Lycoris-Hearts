use super::*;
use std::sync::atomic::Ordering;

fn bank(bytes: Vec<u8>) -> NativeSoundBankAdmission {
    NativeSoundBankAdmission {
        slot: 1,
        kind: 3,
        alias: 41,
        content_sha256: lycoris_formats::sac::work::hash(&bytes),
        bytes: Arc::new(bytes),
        vocal: None,
        alternate: None,
    }
}

fn vocal(bytes: Vec<u8>, programs: &[u16]) -> NativeVocalBank {
    NativeVocalBank {
        content_sha256: lycoris_formats::sac::work::hash(&bytes),
        bytes: Arc::new(bytes),
        programs: programs.into(),
    }
}

#[test]
fn unchanged_bank_allocations_hash_once_across_repeated_run_admissions() {
    let hashes = BankContentHashCache::new();
    let mut original = bank(vec![1, 2, 3, 4]);
    original.vocal = Some(vocal(vec![5, 6, 7], &[11, 12]));
    original.alternate = Some(vocal(vec![8, 9], &[]));
    for _ in 0..120 {
        // Both the EE service admission and the IOP work binding validate
        // the same source-provider Arc clones during every Run.
        let service = original.clone();
        let work = service.clone();
        assert!(Arc::ptr_eq(&original.bytes, &service.bytes));
        assert!(Arc::ptr_eq(&service.bytes, &work.bytes));
        service.validate_with_hashes(&hashes).unwrap();
        work.validate_with_hashes(&hashes).unwrap();
    }
    assert_eq!(hashes.computed.load(Ordering::Relaxed), 3);
}

#[test]
fn changed_claims_and_admission_domains_are_checked_even_for_cached_bytes() {
    let hashes = BankContentHashCache::new();
    let mut original = bank(vec![1, 2, 3]);
    original.vocal = Some(vocal(vec![4, 5, 6], &[7]));
    original.alternate = Some(vocal(vec![8, 9], &[]));
    original.validate_with_hashes(&hashes).unwrap();
    let mut changed = original.clone();
    changed.content_sha256[0] ^= 1;
    assert!(changed.validate_with_hashes(&hashes).is_err());
    changed = original.clone();
    changed.vocal.as_mut().unwrap().content_sha256[0] ^= 1;
    assert!(changed.validate_with_hashes(&hashes).is_err());
    changed = original.clone();
    changed.alternate.as_mut().unwrap().content_sha256[0] ^= 1;
    assert!(changed.validate_with_hashes(&hashes).is_err());
    changed = original.clone();
    changed.slot = 10;
    assert!(changed.validate_with_hashes(&hashes).is_err());
    changed = original.clone();
    changed.kind = 5;
    assert!(changed.validate_with_hashes(&hashes).is_err());
    changed = original.clone();
    changed.vocal.as_mut().unwrap().programs = vec![1, 2, 3, 4, 5].into();
    assert!(changed.validate_with_hashes(&hashes).is_err());
    assert_eq!(hashes.computed.load(Ordering::Relaxed), 3);
    original.validate_with_hashes(&hashes).unwrap();
}

#[test]
fn new_or_copy_on_write_mutated_bank_bytes_cannot_reuse_a_saved_identity() {
    let hashes = BankContentHashCache::new();
    let original = bank(vec![1, 2, 3]);
    original.validate_with_hashes(&hashes).unwrap();
    let mut copied = original.clone();
    copied.bytes = Arc::new(original.bytes.as_ref().clone());
    Arc::get_mut(&mut copied.bytes).unwrap()[1] ^= 1;
    assert!(copied.validate_with_hashes(&hashes).is_err());
    let mut detached = original.clone();
    Arc::make_mut(&mut detached.bytes)[2] ^= 1;
    assert!(!Arc::ptr_eq(&original.bytes, &detached.bytes));
    assert!(detached.validate_with_hashes(&hashes).is_err());
    assert_eq!(hashes.computed.load(Ordering::Relaxed), 3);
    original.validate_with_hashes(&hashes).unwrap();
    detached.content_sha256 = lycoris_formats::sac::work::hash(&detached.bytes);
    detached.validate_with_hashes(&hashes).unwrap();
    assert_eq!(hashes.computed.load(Ordering::Relaxed), 3);
}

#[test]
fn new_vocal_and_alternate_bytes_are_validated_independently() {
    let hashes = BankContentHashCache::new();
    let mut original = bank(vec![1, 2, 3]);
    original.vocal = Some(vocal(vec![4, 5, 6], &[7]));
    original.alternate = Some(vocal(vec![8, 9], &[]));
    original.validate_with_hashes(&hashes).unwrap();
    for secondary in [false, true] {
        let mut changed = original.clone();
        let voice = if secondary {
            changed.alternate.as_mut().unwrap()
        } else {
            changed.vocal.as_mut().unwrap()
        };
        Arc::make_mut(&mut voice.bytes)[0] ^= 1;
        assert!(changed.validate_with_hashes(&hashes).is_err());
    }
    assert_eq!(hashes.computed.load(Ordering::Relaxed), 5);
    original.validate_with_hashes(&hashes).unwrap();
}

#[test]
fn cache_pins_allocations_and_enforces_entry_and_capacity_limits() {
    let mut hashes = BankContentHashes {
        entries: std::collections::VecDeque::new(),
        retained_capacity: 0,
    };
    let mut first = Arc::new(vec![1, 2, 3, 4]);
    let second = Arc::new(vec![5, 6, 7, 8]);
    let third = Arc::new(vec![9, 10, 11, 12]);
    for (bytes, value) in [(&first, 1), (&second, 2)] {
        hashes.insert(bytes, [value; 32], 2, 8);
    }
    assert!(
        Arc::get_mut(&mut first).is_none(),
        "a cached allocation is immutable"
    );
    assert_eq!(hashes.get(&first), Some([1; 32]));
    hashes.insert(&third, [3; 32], 2, 8);
    assert_eq!(
        hashes.get(&second),
        None,
        "least recent identity was evicted"
    );
    assert_eq!(hashes.get(&first), Some([1; 32]));
    assert_eq!(hashes.get(&third), Some([3; 32]));
    assert_eq!(hashes.entries.len(), 2);
    assert_eq!(hashes.retained_capacity, 8);

    let mut spare_capacity = Vec::with_capacity(32);
    spare_capacity.push(13);
    let spare_capacity = Arc::new(spare_capacity);
    hashes.insert(&spare_capacity, [4; 32], 2, 8);
    assert_eq!(
        hashes.get(&spare_capacity),
        None,
        "budget counts capacity, not length"
    );
    assert_eq!(hashes.retained_capacity, 8);

    let large = Arc::new(vec![0; 7]);
    hashes.insert(&large, [5; 32], 4, 8);
    assert_eq!(
        hashes.entries.len(),
        1,
        "capacity bound applies below entry limit"
    );
    assert_eq!(hashes.retained_capacity, 7);
    assert!(
        Arc::get_mut(&mut first).is_some(),
        "eviction releases the proof's Arc"
    );
}

#[test]
fn secondary_source_selects_every_spoken_family_and_no_ordinary_se() {
    for kind in 0..=4 {
        let mut whole = bank(vec![1, 2, 3, 4]);
        whole.kind = kind;
        whole.alternate = Some(vocal(vec![8, 9], &[]));
        whole.validate().unwrap();
    }
    let mut event = bank(vec![1, 2, 3, 4]);
    event.kind = 5;
    event.alternate = Some(vocal(vec![8, 9], &[4133]));
    event.validate().unwrap();
    event.alternate = Some(vocal(vec![8, 9], &[]));
    assert!(event.validate().is_err());
    let mut programs = bank(vec![1, 2, 3, 4]);
    programs.alternate = Some(vocal(vec![8, 9], &[4133]));
    assert!(programs.validate().is_err());
}
