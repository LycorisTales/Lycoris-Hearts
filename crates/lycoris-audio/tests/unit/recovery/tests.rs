use super::*;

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
