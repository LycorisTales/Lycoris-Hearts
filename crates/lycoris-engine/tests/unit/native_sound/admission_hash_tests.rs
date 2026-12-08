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
        alternates: Default::default(),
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
    original.alternates[0] = Some(vocal(vec![8, 9], &[]));
    for _ in 0..120 {
        // Both the EE service's bank load and the IOP work binding validate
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
