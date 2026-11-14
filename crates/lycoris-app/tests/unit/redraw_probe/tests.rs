use super::WaitReason;
use crate::frame_pacing::PacingPhase;
use crate::playback::gate_miss::GateMiss;
use lycoris_core::Tick;

#[test]
fn wait_reason_names_the_branch_that_refused() {
    let gate = GateMiss::NotDue {
        tick: 7,
        eligible: Some(6),
    };
    let playing = Some((1, PacingPhase::Playing));
    assert_eq!(
        WaitReason::of(None, Some((1, Tick(7))), None, gate),
        WaitReason::StatusLock
    );
    assert_eq!(
        WaitReason::of(playing, None, None, gate),
        WaitReason::Gate(gate)
    );
    assert_eq!(
        WaitReason::of(playing, Some((2, Tick(7))), None, gate),
        WaitReason::Epoch
    );
    assert_eq!(
        WaitReason::of(playing, Some((1, Tick(7))), Some((1, 7)), gate),
        WaitReason::Painted(7)
    );
    assert_eq!(
        WaitReason::of(
            Some((1, PacingPhase::Stopped)),
            Some((1, Tick(8))),
            Some((1, 7)),
            gate
        ),
        WaitReason::Phase(PacingPhase::Stopped)
    );
    assert_eq!(gate.detail(), "7>6");
}
