use super::*;

#[test]
fn watchdog_only_times_continuously_queued_audio_on_a_started_stream() {
    let mut watch = OutputWatch::default();
    let now = Instant::now();
    assert!(!watch.stalled(now, 0, 800));
    assert!(!watch.stalled(now + STALL_TIMEOUT, 0, 800));
    watch.started = true;
    assert!(!watch.stalled(now + 2 * STALL_TIMEOUT, 0, 800));
    assert!(!watch.stalled(now + 3 * STALL_TIMEOUT, 400, 800));
    assert!(!watch.stalled(now + 4 * STALL_TIMEOUT, 800, 800));
    let queued = now + 10 * STALL_TIMEOUT;
    assert!(!watch.stalled(queued, 800, 1600));
    assert!(!watch.stalled(queued + STALL_TIMEOUT / 2, 800, 2400));
    assert!(watch.stalled(queued + STALL_TIMEOUT, 800, 2400));
    assert!(!watch.stalled(queued + 2 * STALL_TIMEOUT, 1600, 2400));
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
