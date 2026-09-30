use super::*;

#[test]
fn the_resume_rule_skips_the_outage_and_lands_on_a_block_boundary() {
    // 100 ms of outage at 48 kHz is 4,800 frames: six 800-frame ticks.
    assert_eq!(resume_position(0, 100_000, 48_000, 800), 4_800);
    // Anything inside a tick rounds up to the next one; nothing resumes
    // half way through a block the timeline renders whole.
    assert_eq!(resume_position(1, 0, 48_000, 800), 800);
    assert_eq!(resume_position(800, 0, 48_000, 800), 800);
    assert_eq!(resume_position(801, 100, 48_000, 800), 1_600);
    // A zero block size cannot divide by zero.
    assert_eq!(resume_position(5, 0, 48_000, 0), 5);
}

#[test]
fn a_gap_reports_its_span_and_never_becomes_silence() {
    let gap = DeviceGap {
        cause: LossCause::Simulated,
        generation_before: 1,
        generation_after: 2,
        timeline_sample_lost_from: 96_000,
        timeline_sample_resumed_at: 100_000,
        timeline_frames_missed: 4_000,
        device_frames_discarded: 1_234,
        rate_before: 48_000,
        rate_after: 44_100,
        reopen_attempts: 1,
        outage_micros: 83_000,
    };
    let diagnostic = gap.diagnostic();
    assert_eq!(diagnostic.code, "device.recovered");
    assert!(diagnostic.detail.contains("cause=simulated"));
    assert!(diagnostic.detail.contains("96000..100000"));
    assert!(diagnostic.detail.contains("48000->44100"));
    assert!(diagnostic.detail.contains("not filled with silence"));
}

#[test]
fn loss_causes_name_themselves() {
    assert_eq!(
        LossCause::Reported(DeviceLoss::Lost).label(),
        "device_not_available"
    );
    assert_eq!(LossCause::StartFailed.label(), "stream_start_failed");
    assert_eq!(LossCause::Simulated.label(), "simulated");
}

#[test]
fn a_stale_block_is_refused_by_name() {
    let error: io::Error = SessionError::StaleGeneration {
        submitted: 1,
        current: 2,
    }
    .into();
    assert!(error.to_string().contains("generation 1, not 2"));
    let error: io::Error = SessionError::BlockTooLarge {
        frames: 900,
        limit: 800,
    }
    .into();
    assert!(error.to_string().contains("900 frames exceeds the 800"));
}

#[test]
fn totals_sum_across_devices() {
    let mut totals = SessionTotals::default();
    let stats = DeviceStats::default();
    stats.callbacks.store(10, Ordering::Relaxed);
    stats.rendered_frames.store(4_800, Ordering::Relaxed);
    stats.underrun_chunks.store(2, Ordering::Relaxed);
    totals.absorb(&stats);
    totals.absorb(&stats);
    assert_eq!(totals.callbacks, 20);
    assert_eq!(totals.rendered_frames, 9_600);
    assert_eq!(totals.underrun_chunks, 4);
    assert_eq!(totals.missing_frames, 0);
}
