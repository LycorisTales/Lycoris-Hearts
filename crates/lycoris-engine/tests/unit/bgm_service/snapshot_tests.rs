//! Session snapshots of the BGM service: a frozen cut through encode/decode,
//! `restore_snapshot`, and the bounded clock journal.
use super::*;
use crate::native_sound::{
    NativeSePlay, NativeSoundBankAdmission, NativeSoundCommand, NativeSoundPcm, NativeSoundProfile,
    NativeSoundStep, NativeSoundWork, RoomParameters,
};

/// A minimal saveable driver: an IOP frame and a level its PCM follows.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct SavedSound {
    profile: NativeSoundProfile,
    frame: u64,
    level: i16,
    commands: u64,
}

impl SavedSound {
    fn cold(depth: i16) -> Self {
        Self {
            profile: NativeSoundProfile {
                rooms: [RoomParameters {
                    mode: 5,
                    depth,
                    delay: 0,
                    feedback: 0,
                    distance_curve: [1, 126, 100, 2500],
                }; 8],
            },
            frame: 0,
            level: 0,
            commands: 0,
        }
    }
}

impl NativeSoundWork for SavedSound {
    fn profile(&self) -> &NativeSoundProfile {
        &self.profile
    }
    fn iop_frame(&self) -> u64 {
        self.frame
    }
    fn bank_prepared(&self, _: NativeSePlay) -> bool {
        false
    }
    fn bind_bank(&self, _: &NativeSoundBankAdmission) -> io::Result<Arc<dyn NativeSoundWork>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "snapshot fixture has no sound banks",
        ))
    }
    fn advance(
        &self,
        credit: &BgmClockCredit,
        commands: &[(u64, NativeSoundCommand)],
    ) -> io::Result<NativeSoundStep> {
        if Some(credit.iop_frame) != self.frame.checked_add(1) {
            return Err(invalid("snapshot fixture requires its next sound credit"));
        }
        let mut next = self.clone();
        next.frame = credit.iop_frame;
        next.level = next.level.wrapping_add(7);
        next.commands += commands.len() as u64;
        let pcm: Arc<[[i16; 2]]> = vec![[next.level, -next.level]; 800].into();
        Ok(NativeSoundStep {
            next: Arc::new(next),
            receipts: Vec::new(),
            output: NativeSoundPcm {
                ee_tick: credit.ee_tick,
                iop_frame: credit.iop_frame,
                service_serial: credit.serial,
                pcm,
                alternate_pcm: Default::default(),
                speech_pcm: None,
                felt_pcm: None,
                sounding_se: 0,
                sounding_voice: 0,
                writes: Arc::from([]),
            },
        })
    }
    fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        self.profile.fold_digest(word);
        fold64(self.frame, word);
        word(self.level as u32);
        fold64(self.commands, word);
    }
    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }
    fn validate(&self) -> io::Result<()> {
        Ok(())
    }
    fn snapshot(&self) -> io::Result<Vec<u8>> {
        crate::snapshot::encode(self)
    }
    fn restore_snapshot(&self, bytes: &[u8]) -> io::Result<Arc<dyn NativeSoundWork>> {
        let saved: Self = crate::snapshot::decode(bytes, None)?;
        if saved.profile != self.profile {
            return Err(invalid("snapshot fixture profile differs"));
        }
        Ok(Arc::new(saved))
    }
}

fn cold(depth: i16) -> Arc<dyn NativeSoundWork> {
    Arc::new(SavedSound::cold(depth))
}

fn sound_service() -> BgmService {
    BgmService::new_with_sound(QualifiedBgmInit::usa_small_ring(false), cold(0x3fff)).unwrap()
}

fn digest_of(cut: &BgmFrozenCut) -> [u8; 32] {
    let mut hash = lycoris_core::digest::Digest::new();
    cut.fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
    hash.finish()
}

/// One idle Run from a resumed or initial service; leaves it resumed.
fn run_idle(service: &BgmService) {
    let base = service.freeze(BgmBarrierKind::Run).unwrap();
    let credit = base
        .clock()
        .next(BgmCreditKind::BeforeRun, base.cut.ee_tick + 1)
        .unwrap();
    let staged = service.stage_before_run(credit).unwrap();
    let mut controller = BgmController::new(service.profile()).unwrap();
    controller.restore(&staged.candidate.control).unwrap();
    controller.observe(&staged.candidate.callbacks).unwrap();
    let step = controller
        .run_sound(
            1.0,
            staged
                .candidate
                .source_boundary(staged.candidate.cut.ee_tick),
        )
        .unwrap();
    let committed = service
        .commit_run(BgmRunCommit {
            from: staged.from,
            ee_tick: staged.candidate.cut.ee_tick,
            controller: step.snapshot,
            consumed_receipt: staged
                .candidate
                .callbacks
                .last()
                .map_or(staged.candidate.consumed_receipt, |row| row.serial),
            commands: step.commands.into(),
            effects: step.effects.into(),
        })
        .unwrap();
    service.resume(committed.frozen.cut).unwrap();
}

/// Held credits at the resumed service's current tick.
fn hold(service: &BgmService, count: usize) {
    let tick = service.cut().unwrap().ee_tick;
    for _ in 0..count {
        service.held_credit(tick).unwrap().unwrap();
    }
}

/// Runs and holds that both an original and a restored service replay.
fn play_on(service: &BgmService) -> BgmFrozenCut {
    for _ in 0..3 {
        run_idle(service);
        hold(service, 2);
    }
    service.freeze(BgmBarrierKind::Save).unwrap()
}

#[test]
fn frozen_cut_round_trips_and_restores_into_the_uninterrupted_future() {
    let service = sound_service();
    run_idle(&service);
    hold(&service, 3);
    run_idle(&service);
    let saved = service.freeze(BgmBarrierKind::Save).unwrap();
    saved.validate().unwrap();

    let bytes = crate::snapshot::encode(&saved).unwrap();
    let loaded: BgmFrozenCut = crate::snapshot::decode_session(&bytes, Some(cold(0x3fff))).unwrap();
    loaded.validate().unwrap();
    assert_eq!(digest_of(&loaded), digest_of(&saved));
    assert_eq!(
        loaded.work.runtime_fingerprint(),
        saved.work.runtime_fingerprint()
    );
    assert_eq!(loaded.clock(), saved.clock());
    assert_eq!(crate::snapshot::encode(&loaded).unwrap(), bytes);
    // The driver is rebuilt only on a cold driver of the same profile.
    assert!(crate::snapshot::decode::<BgmFrozenCut>(&bytes, None).is_err());
    assert!(crate::snapshot::decode_session::<BgmFrozenCut>(&bytes, Some(cold(0x1fff))).is_err());

    // A fresh session's service takes the loaded cut with no earlier journal.
    let fresh = sound_service();
    fresh.restore_snapshot(loaded.clone(), 1).unwrap();
    assert_eq!(
        digest_of(&fresh.freeze(BgmBarrierKind::Seek).unwrap()),
        digest_of(&saved)
    );
    assert!(fresh.peek_batch().unwrap().is_none());
    assert_eq!(
        fresh.status().unwrap().last_acknowledged_service_serial,
        saved.cut.accepted_credit
    );
    assert!(
        fresh
            .journal_through(saved.cut.accepted_credit)
            .unwrap()
            .is_empty()
    );
    assert!(
        fresh
            .journal_through(saved.cut.accepted_credit - 1)
            .is_err()
    );
    // Same barrier and attachment rules as `restore`.
    assert!(fresh.restore_snapshot(loaded.clone(), 1).is_err());

    // Both continue identically: the loaded run is the uninterrupted run.
    service.resume(saved.cut).unwrap();
    fresh.resume(saved.cut).unwrap();
    let expected = play_on(&service);
    let restored = play_on(&fresh);
    assert_eq!(digest_of(&restored), digest_of(&expected));
    assert_eq!(restored.cut, expected.cut);
    // The restored journal holds exactly the credits after the cut.
    let full = service
        .journal_through(expected.cut.accepted_credit)
        .unwrap();
    assert_eq!(
        fresh.journal_through(expected.cut.accepted_credit).unwrap(),
        spans_after(&full, saved.cut.accepted_credit).unwrap()
    );
}

#[serde_with::serde_as]
#[derive(serde::Serialize, serde::Deserialize)]
struct AroundSound {
    #[serde_as(as = "crate::snapshot::Shared")]
    before: Arc<[u16]>,
    #[serde_as(as = "Option<crate::snapshot::SharedSound>")]
    sound: Option<Arc<dyn NativeSoundWork>>,
    #[serde_as(as = "crate::snapshot::Shared")]
    after: Arc<[u16]>,
    #[serde_as(as = "Option<crate::snapshot::SharedSound>")]
    again: Option<Arc<dyn NativeSoundWork>>,
}

/// The driver encodes and decodes its own bytes inside the session's; the
/// session's shared values on either side of it must keep their identity.
#[test]
fn shared_values_around_a_saved_driver_keep_their_identity() {
    let table: Arc<[u16]> = Arc::from([1, 2, 3]);
    let sound = cold(0x3fff);
    let value = AroundSound {
        before: table.clone(),
        sound: Some(sound.clone()),
        after: table,
        again: Some(sound),
    };
    let bytes = crate::snapshot::encode(&value).unwrap();
    let loaded: AroundSound = crate::snapshot::decode_session(&bytes, Some(cold(0x3fff))).unwrap();
    assert!(Arc::ptr_eq(&loaded.before, &loaded.after));
    assert_eq!(&*loaded.after, &[1, 2, 3]);
    let (Some(sound), Some(again)) = (&loaded.sound, &loaded.again) else {
        panic!("saved drivers were lost");
    };
    assert!(Arc::ptr_eq(sound, again));
}

#[test]
fn a_journal_starting_at_a_cut_continues_and_forgets_exactly() {
    // Four Runs, each followed by two held credits: twelve credits.
    let mut full = BgmCreditJournal::default();
    for tick in 1..=4 {
        let credit = full.clock().next(BgmCreditKind::BeforeRun, tick).unwrap();
        full.push(credit).unwrap();
        for _ in 0..2 {
            let credit = full.clock().next(BgmCreditKind::Held, tick).unwrap();
            full.push(credit).unwrap();
        }
    }
    assert_eq!(full.base(), BgmClockState::default());
    assert_eq!(
        BgmCreditJournal::from_spans(full.spans().to_vec(), 4).unwrap(),
        full
    );

    // Serial 5 is the first held credit of tick 2, inside a span.
    let cut = full.through(5).unwrap().clock();
    assert_eq!(cut.held_at_tick, 1);
    let mut resumed = BgmCreditJournal::starting_at(cut);
    assert_eq!((resumed.base(), resumed.clock()), (cut, cut));
    assert!(resumed.spans().is_empty());
    assert!(
        BgmCreditJournal::starting_at(cut)
            .push(full.credit(7).unwrap())
            .is_err()
    );
    for serial in 6..=12 {
        resumed.push(full.credit(serial).unwrap()).unwrap();
    }
    assert_eq!(resumed.clock(), full.clock());
    assert_eq!(resumed.credit(5), None);
    assert_eq!(resumed.credit(9), full.credit(9));
    assert!(resumed.through(4).is_err());
    assert_eq!(
        resumed.through(5).unwrap(),
        BgmCreditJournal::starting_at(cut)
    );
    assert_eq!(
        resumed.through(9).unwrap().clock(),
        full.through(9).unwrap().clock()
    );

    // Forgetting splits that span exactly: the same journal as the resumed one.
    let mut bounded = full.clone();
    bounded.forget_before(5).unwrap();
    assert_eq!(bounded, resumed);
    assert!(bounded.through(4).is_err());
    bounded.forget_before(3).unwrap();
    assert_eq!(bounded, resumed);
    assert!(bounded.forget_before(13).is_err());
    bounded.forget_before(12).unwrap();
    assert!(bounded.spans().is_empty());
    assert_eq!(
        (bounded.base(), bounded.clock()),
        (full.clock(), full.clock())
    );
    let next = full.clock().next(BgmCreditKind::Held, 4).unwrap();
    bounded.push(next).unwrap();
    assert_eq!(bounded.credit(13), Some(next));
}

#[test]
fn a_forgotten_journal_refuses_earlier_cuts_and_keeps_later_ones() {
    let service = BgmService::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
    let initial = service.freeze(BgmBarrierKind::Checkpoint).unwrap();
    service.resume(initial.cut).unwrap();
    service.held_credit(0).unwrap().unwrap();
    let early = service.freeze(BgmBarrierKind::Save).unwrap();
    service.resume(early.cut).unwrap();
    run_idle(&service);
    hold(&service, 3);
    let origin = service.freeze(BgmBarrierKind::Save).unwrap();
    service.resume(origin.cut).unwrap();
    run_idle(&service);
    hold(&service, 1);
    let later = service.freeze(BgmBarrierKind::Save).unwrap();

    service
        .forget_journal_before(origin.cut.accepted_credit)
        .unwrap();
    assert!(
        service
            .journal_through(origin.cut.accepted_credit - 1)
            .is_err()
    );
    assert!(
        service
            .journal_through(origin.cut.accepted_credit)
            .unwrap()
            .is_empty()
    );
    let tail = service.journal_through(later.cut.accepted_credit).unwrap();
    assert_eq!(
        tail.first().map(|span| span.first_serial),
        Some(origin.cut.accepted_credit + 1)
    );
    // Cuts before the retained history are refused by every restore.
    assert!(service.restore(early, 1).is_err());
    // The origin still restores.
    service.restore(origin.clone(), 1).unwrap();
    assert_eq!(
        digest_of(&service.freeze(BgmBarrierKind::Seek).unwrap()),
        digest_of(&origin)
    );
}

/// A state saved while held credits' batches are still in the physical
/// outbox. Those batches are PCM at or before the cut; the restored service
/// re-derives everything after it, so its first batch is the uninterrupted
/// session's next batch, PCM and sound lane included.
#[test]
fn undelivered_held_batches_lose_nothing_after_the_cut() {
    let service = sound_service();
    run_idle(&service);
    hold(&service, 2);
    let status = service.status().unwrap();
    assert_eq!(status.queued_batches, 2);
    let saved = service.freeze(BgmBarrierKind::Save).unwrap();
    assert!(status.last_queued_service_serial.unwrap() <= saved.cut.accepted_credit);

    let bytes = crate::snapshot::encode(&saved).unwrap();
    let loaded: BgmFrozenCut = crate::snapshot::decode_session(&bytes, Some(cold(0x3fff))).unwrap();
    let fresh = sound_service();
    fresh.restore_snapshot(loaded, 1).unwrap();
    let restored = fresh.status().unwrap();
    // The consumer is re-primed exactly at the saved cut.
    assert_eq!(restored.cut, saved.cut);
    assert_eq!(
        restored.last_output_span_serial,
        saved.last_output_span_serial()
    );
    assert_eq!(restored.queued_batches, 0);

    // The uninterrupted session delivers its outbox, then both play on.
    while let Some(batch) = service.peek_batch().unwrap() {
        service
            .ack_batch(BgmBatchAck {
                session_generation: batch.session_generation,
                service_serial: batch.service_serial,
                disposition: BgmBatchDisposition::Accepted,
            })
            .unwrap();
    }
    service.resume(saved.cut).unwrap();
    fresh.resume(saved.cut).unwrap();
    hold(&service, 1);
    hold(&fresh, 1);
    let expected = service.peek_batch().unwrap().unwrap();
    let next = fresh.peek_batch().unwrap().unwrap();
    assert_eq!(next.service_serial, saved.cut.accepted_credit + 1);
    assert!(next.sound_output.is_some());
    assert_eq!(
        BgmCommittedBatch {
            session_generation: expected.session_generation,
            ..next
        },
        expected
    );
}
