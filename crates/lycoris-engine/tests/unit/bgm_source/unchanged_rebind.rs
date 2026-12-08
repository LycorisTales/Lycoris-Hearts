//! Loading a sound bank again when it would bind nothing keeps the driver and the
//! whole Run; any other bank load still binds.

use super::*;
use crate::{
    bgm_service::BgmCreditKind,
    native_sound::{
        NativeSePlay, NativeSoundBankAdmission, NativeSoundCommand, NativeSoundPcm,
        NativeSoundProfile, NativeSoundStep, NativeSoundWork, RoomParameters,
    },
};

/// Fails every bind, so a Run with a bank load succeeds only when the bind is
/// skipped.
#[derive(Clone, Debug)]
struct RebindProbe {
    profile: NativeSoundProfile,
    frame: u64,
    unchanged: bool,
}

impl NativeSoundWork for RebindProbe {
    fn profile(&self) -> &NativeSoundProfile {
        &self.profile
    }

    fn iop_frame(&self) -> u64 {
        self.frame
    }

    fn bank_prepared(&self, _: NativeSePlay) -> bool {
        true
    }

    fn bind_bank(&self, _: &NativeSoundBankAdmission) -> io::Result<Arc<dyn NativeSoundWork>> {
        Err(io::Error::other("bind reached"))
    }

    fn binds_unchanged(&self, _: &NativeSoundBankAdmission) -> bool {
        self.unchanged
    }

    fn advance(
        &self,
        credit: &BgmClockCredit,
        _: &[(u64, NativeSoundCommand)],
    ) -> io::Result<NativeSoundStep> {
        let pcm: Arc<[[i16; 2]]> = vec![[0, 0]; 800].into();
        Ok(NativeSoundStep {
            next: Arc::new(Self {
                frame: credit.iop_frame,
                ..self.clone()
            }),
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
        word(self.frame as u32);
        word((self.frame >> 32) as u32);
        word(u32::from(self.unchanged));
    }

    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }

    fn validate(&self) -> io::Result<()> {
        Ok(())
    }
}

fn source(unchanged: bool) -> BgmWorkState {
    let mut state = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
    state.sound = Some(Arc::new(RebindProbe {
        profile: NativeSoundProfile {
            rooms: [RoomParameters {
                mode: 0,
                depth: 0,
                delay: 0,
                feedback: 0,
                distance_curve: [1, 126, 100, 2500],
            }; 8],
        },
        frame: state.controls.iop_frame,
        unchanged,
    }));
    state
}

fn next_credit(state: &BgmWorkState) -> BgmClockCredit {
    BgmClockCredit {
        serial: state.last_credit_serial + 1,
        ee_tick: 1,
        iop_frame: state.controls.iop_frame + 1,
        kind: BgmCreditKind::BeforeRun,
        dma_frames: 800,
    }
}

/// A prepared battle bank, loaded again every Run.
fn battle_bank() -> NativeSoundBankAdmission {
    let bytes = Arc::new(vec![0x5a_u8; 64]);
    NativeSoundBankAdmission {
        slot: 1,
        kind: 0,
        alias: 0,
        content_sha256: lycoris_formats::sac::work::hash(&bytes),
        bytes,
        vocal: None,
        alternates: Default::default(),
    }
}

#[test]
fn unchanged_admission_skips_the_bind() {
    let state = source(true);
    let credit = next_credit(&state);
    let budget = BgmWorkBudget::default();
    let skipped = state
        .execute_with_sound(&[], &[battle_bank()], &credit, &[], budget)
        .unwrap();
    let plain = state
        .execute_with_sound(&[], &[], &credit, &[], budget)
        .unwrap();
    assert_eq!(skipped.receipts, plain.receipts);
    assert_eq!(skipped.sound_output, plain.sound_output);
    assert_eq!(skipped.next.digest(), plain.next.digest());
}

#[test]
fn changed_admission_still_binds() {
    let state = source(false);
    let credit = next_credit(&state);
    let budget = BgmWorkBudget::default();
    let error = state
        .execute_with_sound(&[], &[battle_bank()], &credit, &[], budget)
        .unwrap_err();
    assert_eq!(error.to_string(), "bind reached");
}
