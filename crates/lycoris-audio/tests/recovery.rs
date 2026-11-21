//! Device recovery accounting without a physical device: resume behavior after an outage. Real
//! device opening and recovery can be inspected with lycoris audio-device-probe.
use lycoris_audio::recovery::resume_position;
use std::io;

const TIMELINE_RATE: u32 = 48_000;
const TICK_FRAMES: usize = 800;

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
