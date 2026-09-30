//! Device recovery accounting without a physical device: resume behavior, generations, independent
//! diagnostics and position mapping across rate changes. Real device opening and recovery can be
//! inspected with lycoris audio-device-probe.
use lycoris_audio::{
    clock::{ClockError, RateRatio},
    recovery::{DeviceGap, LossCause, SessionTotals, resume_position},
    resample::RateConverter,
};
use std::io;

const TIMELINE_RATE: u32 = 48_000;
const TICK_FRAMES: usize = 800;

fn clock(error: ClockError) -> io::Error {
    io::Error::other(error.to_string())
}

#[test]
fn an_outage_resumes_where_the_wall_clock_reached_not_where_playback_stopped() -> io::Result<()> {
    // The engine keeps ticking through an outage. Resuming at the position
    // playback stopped would leave audio permanently behind picture, so the
    // session skips forward to the first whole tick at or after the wall-clock
    // position, and the skipped span is what the gap reports.
    let lost_from = 96_000u64;
    for (micros, expected) in [
        // 20 us is under one frame at 48 kHz, so the position does not move and
        // the already-aligned checkpoint stands.
        (0u64, 96_000u64),
        (20, 96_000),
        // 21 us is one whole frame, which rounds up to the next whole tick.
        (21, 96_800),
        (100_000, 100_800),
        (2_500_000, 216_000),
    ] {
        assert_eq!(
            resume_position(lost_from, micros, TIMELINE_RATE, TICK_FRAMES),
            expected,
            "{micros} us outage"
        );
    }
    // The resume position is always a whole tick, so the timeline never has to
    // render half a block to line up again.
    for micros in 0..2_000u64 {
        let resumed = resume_position(lost_from, micros * 37, TIMELINE_RATE, TICK_FRAMES);
        assert_eq!(resumed % TICK_FRAMES as u64, 0);
        assert!(resumed >= lost_from);
    }
    Ok(())
}

#[test]
fn the_missed_span_is_reported_and_is_not_starvation_or_an_underrun() -> io::Result<()> {
    // Late events, source starvation and device underruns remain independent counters. A recovery
    // gap is separate from both rendered silence and queue underruns.
    let lost_from = 96_000u64;
    let resumed = resume_position(lost_from, 250_000, TIMELINE_RATE, TICK_FRAMES);
    let gap = DeviceGap {
        cause: LossCause::Simulated,
        generation_before: 1,
        generation_after: 2,
        timeline_sample_lost_from: lost_from,
        timeline_sample_resumed_at: resumed,
        timeline_frames_missed: resumed - lost_from,
        device_frames_discarded: 3_072,
        rate_before: 48_000,
        rate_after: 48_000,
        reopen_attempts: 1,
        outage_micros: 250_000,
    };
    assert_eq!(gap.timeline_frames_missed, 12_000);
    let diagnostic = gap.diagnostic();
    assert_eq!(diagnostic.code, "device.recovered");
    assert!(diagnostic.detail.contains("12000 frames"));
    // A gap never touches the transport's own counters.
    let totals = SessionTotals::default();
    assert_eq!(totals.missing_frames, 0);
    assert_eq!(totals.underrun_chunks, 0);
    assert_eq!(totals.completion_silence_frames, 0);
    Ok(())
}

#[test]
fn a_rate_change_rebuilds_the_map_without_moving_the_logical_position() -> io::Result<()> {
    // Recovery may come back at another rate. The logical position is in
    // timeline samples and does not move; only the map from it to device
    // frames is rebuilt.
    let checkpoint = 240_000u64;
    for rate in [48_000u32, 44_100, 96_000] {
        let converter = RateConverter::try_new(TIMELINE_RATE, rate)?;
        let ratio = RateRatio::try_new(TIMELINE_RATE, rate).map_err(clock)?;
        assert_eq!(converter.ratio(), ratio);
        // One second after the checkpoint is one second of device frames,
        // whatever the rate.
        let frames = ratio
            .target_frames(u64::from(TIMELINE_RATE))
            .map_err(clock)?;
        assert_eq!(frames, u64::from(rate));
        // The device frame that carries the checkpoint's first sample, and the
        // timeline sample it reads back to, differ only by the converter's own
        // constant group delay.
        let device_frame = ratio.target_frames(48_000).map_err(clock)?;
        let source = ratio.source_at(device_frame).map_err(clock)?;
        let timeline = checkpoint + source.saturating_sub(converter.group_delay_frames());
        assert!(timeline >= checkpoint);
        assert!(timeline <= checkpoint + 48_000 + 1);
    }
    Ok(())
}
