//! The expected hash retains the original per-word consumer. The fixture is a
//! digest protocol owner, not an implementation or substitute for native sound.

use super::*;
use crate::native_sound::{
    NativeSePlay, NativeSoundBankAdmission, NativeSoundCommand, NativeSoundProfile,
    NativeSoundStep, NativeSoundWork, RoomParameters,
};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

#[derive(Debug)]
struct DigestWords {
    profile: NativeSoundProfile,
    words: Vec<u32>,
    shared_word: Arc<AtomicU32>,
    folds: Arc<AtomicUsize>,
}

impl DigestWords {
    fn new(count: usize) -> Self {
        Self {
            profile: NativeSoundProfile {
                libsd_sha256: [0; 32],
                driver_sha256: [[0; 32]; 3],
                rooms: [RoomParameters {
                    mode: 0,
                    depth: 0,
                    delay: 0,
                    feedback: 0,
                    distance_curve: [1, 126, 100, 2500],
                }; 8],
                room_table_sha256: [0; 32],
            },
            words: (0..count)
                .map(|index| (index as u32).wrapping_mul(0x9e37_79b9).rotate_left(11))
                .collect(),
            shared_word: Arc::new(AtomicU32::new(0)),
            folds: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl NativeSoundWork for DigestWords {
    fn profile(&self) -> &NativeSoundProfile {
        &self.profile
    }

    fn iop_frame(&self) -> u64 {
        0
    }

    fn bank_prepared(&self, _: NativeSePlay) -> bool {
        false
    }

    fn bind_bank(&self, _: &NativeSoundBankAdmission) -> io::Result<Arc<dyn NativeSoundWork>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "digest-only fixture has no bank admission",
        ))
    }

    fn advance(
        &self,
        _: &BgmClockCredit,
        _: &[(u64, NativeSoundCommand)],
    ) -> io::Result<NativeSoundStep> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "digest-only fixture has no source clock",
        ))
    }

    fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        self.folds.fetch_add(1, Ordering::SeqCst);
        word(self.shared_word.load(Ordering::SeqCst));
        for &value in &self.words {
            word(value);
        }
    }

    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.words.capacity() * std::mem::size_of::<u32>()
    }

    fn validate(&self) -> io::Result<()> {
        Ok(())
    }
}

fn legacy_digest(work: &BgmWorkState) -> [u8; 32] {
    let mut hash = Sha256::new();
    work.fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
    hash.finish()
}

#[test]
fn word_batched_digest_matches_original_consumer_at_every_block_remainder() {
    // Consecutive payload lengths cross every remainder regardless of the
    // canonical BgmWorkState prefix. The large cases match and exceed the
    // 98,368 reverb-memory words in one native SoundLane.
    for count in (0..=68).chain([98_368, 98_369]) {
        let sound = Arc::new(DigestWords::new(count));
        let folds = sound.folds.clone();
        let mut work = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
        work.sound = Some(sound);
        assert_eq!(work.digest(), legacy_digest(&work), "payload words={count}");
        assert_eq!(folds.load(Ordering::SeqCst), 2);
    }
}

#[test]
fn word_batched_digest_keeps_all_mutable_words_and_fresh_sound_traversal() {
    let sound = Arc::new(DigestWords::new(98_368));
    let shared_word = sound.shared_word.clone();
    let folds = sound.folds.clone();
    let mut work = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
    work.sound = Some(sound);
    let first = work.digest();
    assert_eq!(folds.load(Ordering::SeqCst), 1);

    // A NativeSoundWork contract violation must remain detectable by every
    // fresh acceptance traversal. Arc identity may never mask this change.
    shared_word.store(0x8000_ffff, Ordering::SeqCst);
    let changed_sound = work.digest();
    assert_ne!(changed_sound, first);
    assert_eq!(folds.load(Ordering::SeqCst), 2);
    assert_eq!(changed_sound, legacy_digest(&work));

    work.next_receipt_serial = 0x1234_5678_abcd_ef01;
    work.last_credit_serial = u64::MAX;
    work.last_command_serial = 0xfedc_ba98_7654_3210;
    work.controls.register = 0x1234;
    let changed_work = work.digest();
    assert_ne!(changed_work, changed_sound);
    assert_eq!(changed_work, legacy_digest(&work));
}

#[test]
fn word_batched_digest_preserves_work_without_a_sound_owner() {
    let mut work = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
    assert_eq!(work.digest(), legacy_digest(&work));
    work.controls.played_counter = u32::MAX;
    work.controls.iop_frame = 0x0123_4567_89ab_cdef;
    work.last_boundary.iop_frame = work.controls.iop_frame;
    assert_eq!(work.digest(), legacy_digest(&work));
}

fn portable_runtime_reference(work: &BgmWorkState) -> BgmRuntimeFingerprint {
    // Independent materialized bytes check buffering, domain, byte order, and
    // fixed seed. The live helper uses only a 4 KiB streaming scratch buffer.
    let mut bytes = b"lycoris-bgm-work-runtime-v1\0".to_vec();
    work.fold_digest(&mut |word| bytes.extend_from_slice(&word.to_le_bytes()));
    BgmRuntimeFingerprint(rapidhash::v3::rapidhash_v3_seeded(
        &bytes,
        &RapidSecrets::seed(0),
    ))
}

#[test]
fn runtime_fingerprint_matches_portable_v3_bytes_across_block_boundaries() {
    for count in (0..=1_040).chain([98_368, 98_369]) {
        let mut work = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
        work.sound = Some(Arc::new(DigestWords::new(count)));
        assert_eq!(
            work.runtime_fingerprint(),
            portable_runtime_reference(&work)
        );
    }
}

#[test]
fn owned_head_fresh_fingerprint_covers_all_words_without_retained_proof_storage() {
    for count in [0, 17, 98_368, 262_145] {
        let sound = Arc::new(DigestWords::new(count));
        let shared = sound.shared_word.clone();
        let mut work = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
        work.sound = Some(sound);
        let canonical = work.digest();
        let head = BgmOwnedHead::seal(work.clone());
        assert_eq!(head.fingerprint, portable_runtime_reference(&work));
        assert!(head.matches_fresh());
        assert_eq!(work.digest(), canonical);
        assert_eq!(canonical, legacy_digest(&work));
        shared.store(0xfeed_1234, Ordering::SeqCst);
        assert!(!head.matches_fresh(), "interior mutation count={count}");
        assert_ne!(work.runtime_fingerprint(), head.fingerprint);
        assert_ne!(work.digest(), canonical);
    }
}

#[test]
fn fresh_runtime_fingerprint_observes_tail_and_extent_beyond_old_receipt_limit() {
    let count = 262_144 + 17;
    let mut work = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
    work.sound = Some(Arc::new(DigestWords::new(count)));
    let fingerprint = work.runtime_fingerprint();
    for mutation in 0..3 {
        let mut changed = DigestWords::new(count);
        match mutation {
            0 => *changed.words.last_mut().unwrap() ^= 0x8000_0000,
            1 => {
                changed.words.pop();
            }
            _ => changed.words.push(0),
        }
        let mut candidate = work.clone();
        candidate.sound = Some(Arc::new(changed));
        assert_ne!(
            candidate.runtime_fingerprint(),
            fingerprint,
            "tail mutation={mutation}"
        );
        assert_eq!(
            candidate.runtime_fingerprint(),
            portable_runtime_reference(&candidate)
        );
    }
}
