use super::*;
use crate::sequencer::{PlaySe, SeParams};

fn clock_error(error: ClockError) -> io::Error {
    io::Error::other(error.to_string())
}

/// A lane with no sound service takes every request, decodes none of them and
/// renders silence on every lane.
#[test]
fn a_timeline_without_the_sound_service_is_silent_and_drops_its_requests() -> io::Result<()> {
    let mut timeline = AudioTimeline::try_new(48_000, 60, 1, 64).map_err(clock_error)?;
    timeline.arm_secondary_voice_lane(0);
    assert!(timeline.secondary_voice_lane());
    let voice = crate::voice_schedule::VoiceRequest::new(340_201, 1)
        .ok_or_else(|| io::Error::other("voice alias overflowed"))?;
    for tick in 0..3 {
        timeline.submit_se(ScheduledRequest {
            tick,
            order: 0,
            request: AudioRequest::PlaySe(PlaySe {
                bank: 0,
                id: 1,
                packed: 0,
                positional: false,
                spatial: None,
                params: SeParams {
                    p5: 0,
                    p6: 0x70,
                    p7: 0x40,
                    p8: 0,
                },
            }),
        });
        timeline.submit_voice(ScheduledVoice {
            tick,
            order: 1,
            request: voice,
        });
        timeline.submit_se(ScheduledRequest {
            tick,
            order: 2,
            request: AudioRequest::StopSe {
                key: 0x2000_0000,
                mask: 0x7000_0000,
                fade: 6,
            },
        });
    }
    assert_eq!(timeline.pending_ordinary_items(), 12);
    for tick in 0..3 {
        let mut first = vec![7i16; 128];
        let mut second = vec![9i16; 128];
        let report = timeline.render_tick_dual(&mut first, [Some(&mut second), None, None])?;
        assert_eq!((report.tick, report.frames), (tick, 64));
        assert_eq!(report.se, report.voice);
        assert_eq!(
            (report.se.sounding, report.se.peak, report.mix.peak),
            (0, 0, 0)
        );
        assert!(first.iter().chain(&second).all(|sample| *sample == 0));
        assert!(timeline.felt_share().is_empty());
    }
    assert_eq!(timeline.pending_ordinary_items(), 0);
    assert!(!timeline.native_sound_delivery());
    assert!(timeline.take_reports().is_empty());
    let diagnostics = timeline.diagnostics();
    assert_eq!((diagnostics.late_se, diagnostics.late_voice), (0, 0));
    // A held block advances no tick and is silent too.
    let mut held = vec![5i16; 128];
    let report = timeline.render_host_hold_dual(&mut held, Default::default())?;
    assert_eq!(report.tick, 3);
    assert_eq!(timeline.clock().tick(), 3);
    assert!(held.iter().all(|sample| *sample == 0));
    Ok(())
}

/// Arming a lane is idempotent and optional: an unarmed timeline renders the
/// same block through either entry point.
#[test]
fn an_unarmed_timeline_is_exactly_the_single_lane_one() -> io::Result<()> {
    let mut timeline = AudioTimeline::try_new(48_000, 60, 1, 64).map_err(clock_error)?;
    assert!(!timeline.secondary_voice_lane());
    let mut plain = vec![0i16; 128];
    let mut dual = vec![0i16; 128];
    timeline.render_tick(&mut plain)?;
    let mut other = AudioTimeline::try_new(48_000, 60, 1, 64).map_err(clock_error)?;
    // `render_tick_dual` with no second output is `render_tick`.
    other.render_tick_dual(&mut dual, Default::default())?;
    assert_eq!(plain, dual);
    let mut armed = AudioTimeline::try_new(48_000, 60, 1, 64).map_err(clock_error)?;
    armed.arm_secondary_voice_lane(1);
    armed.arm_secondary_voice_lane(1);
    assert!(armed.secondary_voice_lane_armed(1));
    assert!(!armed.secondary_voice_lane_armed(0));
    Ok(())
}

/// A request for a tick already rendered is counted late once, on its own
/// counter.
#[test]
fn late_requests_and_underruns_never_share_a_counter() -> io::Result<()> {
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    for _ in 0..4 {
        timeline.render_tick(&mut out)?;
    }
    assert_eq!(timeline.diagnostics(), AudioDiagnostics::default());
    assert!(
        timeline
            .submit_se(ScheduledRequest {
                tick: 1,
                order: 0,
                request: AudioRequest::Stack {
                    pushed: true,
                    fade: 0,
                },
            })
            .is_some()
    );
    timeline.observe_device_underruns(64);
    let observed = timeline.diagnostics();
    assert_eq!(
        (
            observed.late_se,
            observed.late_voice,
            observed.device_underrun_frames
        ),
        (1, 0, 64)
    );
    Ok(())
}

#[test]
fn master_volume_follows_saturation_and_covers_both_voice_lanes() -> io::Result<()> {
    let mut timeline = AudioTimeline::try_new(48_000, 60, 1, 1).map_err(clock_error)?;
    timeline.arm_secondary_voice_lane(0);
    timeline.se_block[..2].copy_from_slice(&[20_000, -20_000]);
    timeline.voice_block[..2].copy_from_slice(&[20_000, -20_000]);
    timeline.bgm_block[0] = [20_000, -20_000];
    timeline.secondary[0].as_mut().unwrap().block[..2].copy_from_slice(&[20_000, -20_000]);
    timeline.in_game_pause = InGameAudioPause {
        scene_held: true,
        master_volume: 0x17ff,
    };
    let mut first = [0; 2];
    let mut second = [0; 2];
    let levels = timeline.mix(2, &mut first);
    timeline.mix_secondary(2, [Some(&mut second), None, None])?;
    // Static SPU2 volume 0x17ff becomes signed Q15 0x2ffe. The input
    // saturates before the final master multiply, including the negative floor.
    assert_eq!(first, [12_285, -12_286]);
    assert_eq!(second, first);
    assert_eq!(levels.peak, 12_286);
    assert_eq!(levels.clipped, 2);
    assert_eq!(levels.energy, 301_867_021);
    timeline.in_game_pause = InGameAudioPause::default();
    timeline.mix(2, &mut first);
    assert_eq!(first, [32_765, -32_766]);
    Ok(())
}

#[test]
fn pause_state_waits_for_its_tick_and_survives_a_restore() -> io::Result<()> {
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    timeline.arm_secondary_voice_lane(1);
    let mut out = vec![0; DEFAULT_BLOCK_FRAMES * 2];
    let held = InGameAudioPause {
        scene_held: true,
        master_volume: 0x17ff,
    };
    assert!(timeline.submit_tick_state(2, held));
    assert!(timeline.submit_tick_state(7, InGameAudioPause::default()));
    for _ in 0..2 {
        timeline.render_tick(&mut out)?;
        assert_eq!(timeline.in_game_pause(), InGameAudioPause::default());
    }
    timeline.render_tick(&mut out)?;
    assert!(
        !timeline.submit_tick_state(1, InGameAudioPause::default()),
        "a rendered Run keeps its state"
    );
    let checkpoint = timeline.checkpoint();
    assert_eq!(checkpoint.positions().tick, 3);
    for _ in 0..2 {
        for expected_tick in 3..7 {
            let report = timeline.render_tick(&mut out)?;
            assert_eq!(report.tick, expected_tick);
            assert_eq!(timeline.in_game_pause(), held);
            assert_eq!(timeline.clock().sample(), (expected_tick + 1) * 800);
        }
        timeline.render_tick(&mut out)?;
        assert_eq!(timeline.in_game_pause(), InGameAudioPause::default());
        timeline.arm_secondary_voice_lane(0);
        timeline.restore(&checkpoint);
        assert_eq!(timeline.clock().tick(), 3);
        assert_eq!(timeline.in_game_pause(), held);
        assert!(timeline.secondary_voice_lane_armed(1));
        assert!(!timeline.secondary_voice_lane_armed(0));
    }
    Ok(())
}
