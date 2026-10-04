use super::*;
use crate::native_sound::{
    NativeSePlay, NativeSoundBankAdmission, NativeSoundCommand, NativeSoundProfile,
    NativeSoundStep, NativeSoundWork, RoomParameters,
};

// Reports a controlled retention extent for the enclosing bound only. No
// source admission or credited execution is performed by this fixture.
#[derive(Debug)]
struct BudgetSound {
    profile: NativeSoundProfile,
    bytes: usize,
}
impl BudgetSound {
    fn new(bytes: usize) -> Self {
        Self {
            profile: NativeSoundProfile {
                libsd_sha256: [0; 32],
                driver_sha256: [[0; 32]; 3],
                rooms: [RoomParameters {
                    mode: 0,
                    depth: 0,
                    delay: 0,
                    feedback: 0,
                    distance_curve: [0; 4],
                }; 8],
                room_table_sha256: [0; 32],
            },
            bytes,
        }
    }
}
impl NativeSoundWork for BudgetSound {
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
            "retention fixture does not admit banks",
        ))
    }
    fn advance(
        &self,
        _: &BgmClockCredit,
        _: &[(u64, NativeSoundCommand)],
    ) -> io::Result<NativeSoundStep> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "retention fixture does not execute credits",
        ))
    }
    fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(0);
    }
    fn retained_bytes(&self) -> usize {
        self.bytes
    }
    fn validate(&self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn inactive_source_inline_ring_proof_keeps_the_original_aggregate_boundary() -> io::Result<()> {
    let mut state = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false))?;
    assert!(state.current.is_none());
    let domain = work::CHECKPOINT_LIMIT
        + work::PRODUCER_LIMIT
        + 16 * 1024
        + crate::native_sound::SOUND_WORK_LIMIT;
    let bytes = domain
        .checked_add(work::CHECKPOINT_DIGEST_CACHE_HEADER_BYTES)
        .and_then(|limit| limit.checked_sub(state.retained_bytes()))
        .ok_or_else(|| io::Error::other("retention fixture bound overflow"))?;
    state.sound = Some(Arc::new(BudgetSound::new(bytes)));
    assert_eq!(
        state.retained_bytes(),
        domain + work::CHECKPOINT_DIGEST_CACHE_HEADER_BYTES
    );
    state.validate()?;
    state.sound = Some(Arc::new(BudgetSound::new(bytes + 1)));
    let error = state
        .validate()
        .err()
        .ok_or_else(|| io::Error::other("one extra source byte incorrectly bypassed its bound"))?;
    assert!(
        error
            .to_string()
            .contains("retention exceeds bounded checkpoint")
    );
    Ok(())
}
