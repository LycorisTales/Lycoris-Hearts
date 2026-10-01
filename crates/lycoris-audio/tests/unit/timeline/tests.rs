use super::*;

/// The second voice lane shares this timeline's clock, SE driver and BGM
/// stream by construction, so the two mixes can differ only where the
/// voice does.
///
/// The proof does not need a disc: with **no** container in either voice
/// library both lanes render silence and the two blocks are identical, and
/// with a container in one library only, exactly the frames that lane
/// sounds differ. The SE and BGM blocks are the same two slices mixed
/// twice ([`AudioTimeline::mix_secondary`]), which is the property the
/// dual-language export relies on.
#[test]
fn the_two_lanes_mix_the_same_se_and_bgm_blocks() -> io::Result<()> {
    let mut timeline = AudioTimeline::try_new(48_000, 60, 1, 64)
        .map_err(|error| io::Error::other(error.to_string()))?;
    timeline.arm_secondary_voice_lane();
    assert!(timeline.secondary_voice_lane());
    let banks = SeBankSet::new();
    let mut first = vec![7i16; 128];
    let mut second = vec![9i16; 128];
    let report = timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
    assert_eq!(report.frames, 64);
    assert_eq!(
        first, second,
        "with neither lane sounding the two mixes are the same block"
    );
    // A request neither library can answer is counted on both lanes and
    // holds nothing: this is a line voiced in neither release.
    let request = crate::voice_schedule::VoiceRequest::new(340_201, 1)
        .ok_or_else(|| io::Error::other("voice alias overflowed"))?;
    timeline.submit_voice(ScheduledVoice {
        tick: timeline.clock().tick(),
        order: 0,
        request,
    });
    let report = timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
    assert_eq!(report.frames, 64);
    assert_eq!(first, second);
    let (started, unavailable) = timeline.secondary_voice_counts();
    assert_eq!((started, unavailable), (0, 1));
    assert_eq!(timeline.secondary_voice_alias(), None);
    Ok(())
}

/// Arming the lane is idempotent and, above all, **optional**: an
/// unarmed timeline takes `render_tick`'s original path, writes nothing
/// anywhere else and reports no second lane, which is what keeps every
/// existing digest and WAV byte-identical with the mode off.
#[test]
fn an_unarmed_timeline_is_exactly_the_single_lane_one() -> io::Result<()> {
    let mut timeline = AudioTimeline::try_new(48_000, 60, 1, 64)
        .map_err(|error| io::Error::other(error.to_string()))?;
    assert!(!timeline.secondary_voice_lane());
    assert_eq!(timeline.secondary_voice_counts(), (0, 0));
    let banks = SeBankSet::new();
    let mut plain = vec![0i16; 128];
    let mut dual = vec![0i16; 128];
    timeline.render_tick(&banks, &mut plain)?;
    let mut other = AudioTimeline::try_new(48_000, 60, 1, 64)
        .map_err(|error| io::Error::other(error.to_string()))?;
    // `render_tick_dual` with no second output is `render_tick`.
    other.render_tick_dual(&banks, &mut dual, None)?;
    assert_eq!(plain, dual);
    // Arming twice keeps one lane and one library.
    let mut armed = AudioTimeline::try_new(48_000, 60, 1, 64)
        .map_err(|error| io::Error::other(error.to_string()))?;
    armed.arm_secondary_voice_lane().insert(1, vec![0u8; 4]);
    assert_eq!(armed.arm_secondary_voice_lane().len(), 1);
    Ok(())
}

use crate::bgm_schedule::BgmRequest;
use crate::sequencer::{PlaySe, SeParams};
use std::io;

fn clock_error(error: ClockError) -> io::Error {
    io::Error::other(error.to_string())
}

#[test]
fn ticks_map_to_samples_at_the_engine_rate_and_at_ntsc() -> io::Result<()> {
    let clock = AudioClock::try_new(48_000, ENGINE_TICK_RATE, 1).map_err(clock_error)?;
    assert_eq!(clock.sample_of_tick(0).ok(), Some(0));
    assert_eq!(clock.sample_of_tick(1).ok(), Some(800));
    assert_eq!(clock.sample_of_tick(300).ok(), Some(240_000));
    assert_eq!(clock.frames_in_tick(299).ok(), Some(800));

    let mut ntsc = AudioClock::try_new(48_000, 60_000, 1001).map_err(clock_error)?;
    let mut total = 0;
    for _ in 0..1000 {
        total += ntsc.advance().map_err(clock_error)?;
    }
    assert_eq!(total, 800_800);
    assert_eq!(ntsc.sample(), 800_800);
    assert_eq!(ntsc.tick(), 1000);
    // Individual ticks differ; the sum does not drift.
    assert_eq!(ntsc.frames_in_tick(0).ok(), Some(800));
    assert_eq!(ntsc.frames_in_tick(1).ok(), Some(801));
    Ok(())
}

#[test]
fn an_empty_timeline_renders_exact_silence_and_advances_its_clock() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![7i16; DEFAULT_BLOCK_FRAMES * 2];
    let report = timeline.render_tick(&banks, &mut out)?;
    assert_eq!(report.tick, 0);
    assert_eq!(report.start_sample, 0);
    assert_eq!(report.frames, 800);
    assert_eq!(report.mix.peak, 0);
    assert_eq!(report.mix.clipped, 0);
    assert_eq!(report.mix.rms(), 0);
    assert!(out.iter().all(|sample| *sample == 0));
    assert_eq!(timeline.clock().tick(), 1);
    assert_eq!(timeline.clock().sample(), 800);
    let diagnostics = timeline.diagnostics();
    assert_eq!(diagnostics.starvation_frames_bgm, 0);
    assert_eq!(diagnostics.device_underrun_frames, 0);
    Ok(())
}

#[test]
fn the_three_diagnostics_are_separate_counters() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    timeline.render_tick(&banks, &mut out)?;
    timeline.render_tick(&banks, &mut out)?;
    // A late SE request, a late BGM request and a late voice request each
    // move only their own counter.
    assert!(
        timeline
            .submit_se(ScheduledRequest {
                tick: 0,
                order: 0,
                request: AudioRequest::PlaySe(PlaySe {
                    bank: 9,
                    id: 15,
                    packed: 0,
                    positional: false,
                    spatial: None,
                    params: SeParams::default(),
                }),
            })
            .is_some()
    );
    assert!(
        timeline
            .submit_bgm(ScheduledBgm {
                tick: 0,
                order: 1,
                request: BgmRequest::Play { bank: 2 },
            })
            .is_some()
    );
    assert!(
        timeline
            .submit_voice(ScheduledVoice {
                tick: 0,
                order: 2,
                request: crate::voice_schedule::VoiceRequest::new(340_201, 1)
                    .ok_or_else(|| io::Error::other("alias overflow"))?,
            })
            .is_some()
    );
    timeline.observe_device_underruns(12);
    let diagnostics = timeline.diagnostics();
    assert_eq!(diagnostics.late_se, 1);
    assert_eq!(diagnostics.late_bgm, 1);
    assert_eq!(diagnostics.late_voice, 1);
    assert_eq!(diagnostics.device_underrun_frames, 12);
    // Lateness is never turned into starvation, and starvation is never
    // turned into an underrun.
    assert_eq!(diagnostics.starvation_frames_bgm, 0);
    assert_eq!(diagnostics.voice_alias_unavailable, 0);
    assert_eq!(diagnostics.bgm_music_unavailable, 0);
    Ok(())
}

#[test]
fn an_unprepared_voice_alias_is_reported_at_its_own_tick() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    timeline.submit_voice(ScheduledVoice {
        tick: 1,
        order: 0,
        request: crate::voice_schedule::VoiceRequest::new(340_201, 1)
            .ok_or_else(|| io::Error::other("alias overflow"))?,
    });
    timeline.render_tick(&banks, &mut out)?;
    timeline.render_tick(&banks, &mut out)?;
    assert_eq!(timeline.diagnostics().voice_alias_unavailable, 1);
    assert_eq!(timeline.diagnostics().late_voice, 0);
    assert!(timeline.voices().current().is_none());
    Ok(())
}

#[test]
fn a_missing_music_id_is_reported_rather_than_guessed() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    timeline.submit_bgm(ScheduledBgm {
        tick: 0,
        order: 0,
        request: BgmRequest::decode(0x70, 2, &[1_638_400_025, 0])
            .ok_or_else(|| io::Error::other("set_bgm did not decode"))?,
    });
    timeline.submit_bgm(ScheduledBgm {
        tick: 1,
        order: 1,
        request: BgmRequest::Play { bank: 2 },
    });
    timeline.render_tick(&banks, &mut out)?;
    timeline.render_tick(&banks, &mut out)?;
    assert_eq!(timeline.diagnostics().bgm_music_unavailable, 1);
    // Starvation is not incremented: there is no stream to starve.
    assert_eq!(timeline.diagnostics().starvation_frames_bgm, 0);
    assert!(timeline.bgm().is_none());
    let reports = timeline.take_reports();
    assert!(
        reports
            .iter()
            .any(|report| report.code == "audio.bgm.music_unavailable")
    );
    Ok(())
}

#[test]
fn positions_carry_no_device_state_and_track_the_clock() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    for _ in 0..5 {
        timeline.render_tick(&banks, &mut out)?;
    }
    let positions = timeline.positions();
    assert_eq!(positions.tick, 5);
    assert_eq!(positions.sample, 4_000);
    assert_eq!(positions.bgm_music, None);
    assert_eq!(positions.bgm_sample, 0);
    assert_eq!(positions.voice_alias, None);
    assert_eq!(positions.se_sequences, 0);
    let checkpoint = timeline.checkpoint();
    assert_eq!(checkpoint.positions(), positions);
    Ok(())
}

#[test]
fn a_checkpoint_restore_reproduces_the_same_blocks() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![0i16; DEFAULT_BLOCK_FRAMES * 2];
    for _ in 0..3 {
        timeline.render_tick(&banks, &mut out)?;
    }
    let checkpoint = timeline.checkpoint();
    let mut first = Vec::new();
    let mut reports = Vec::new();
    for _ in 0..4 {
        let report = timeline.render_tick(&banks, &mut out)?;
        reports.push(report);
        first.extend_from_slice(&out);
    }
    timeline.restore(&checkpoint)?;
    assert_eq!(timeline.positions(), checkpoint.positions());
    let mut second = Vec::new();
    for expected in &reports {
        let report = timeline.render_tick(&banks, &mut out)?;
        assert_eq!(&report, expected);
        second.extend_from_slice(&out);
    }
    assert_eq!(first, second);
    Ok(())
}

#[test]
fn native_master_follows_saturation_and_covers_both_voice_lanes() -> io::Result<()> {
    let mut timeline = AudioTimeline::try_new(48_000, 60, 1, 1).map_err(clock_error)?;
    timeline.arm_secondary_voice_lane();
    timeline.se_block[..2].copy_from_slice(&[20_000, -20_000]);
    timeline.voice_block[..2].copy_from_slice(&[20_000, -20_000]);
    timeline.bgm_block[0] = [20_000, -20_000];
    timeline.secondary.as_mut().unwrap().block[..2].copy_from_slice(&[20_000, -20_000]);
    timeline.in_game_pause = InGameAudioPause {
        scene_held: true,
        master_volume: 0x17ff,
    };
    let mut first = [0; 2];
    let mut second = [0; 2];
    let levels = timeline.mix(2, &mut first);
    timeline.mix_secondary(2, Some(&mut second))?;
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
fn pause_state_waits_for_its_tick_and_holds_ee_fades_through_restore() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![0; DEFAULT_BLOCK_FRAMES * 2];
    for (order, request) in [
        BgmRequest::Set(crate::bgm_schedule::BgmInfo {
            bank: 2,
            music: 25,
            volume: 25_000,
            ..Default::default()
        }),
        BgmRequest::Play { bank: 2 },
    ]
    .into_iter()
    .enumerate()
    {
        timeline.submit_bgm(ScheduledBgm {
            tick: 0,
            order,
            request,
        });
    }
    timeline.submit_bgm(ScheduledBgm {
        tick: 1,
        order: 0,
        request: BgmRequest::Volume {
            bank: 2,
            volume: 8_000,
            time: 20,
        },
    });
    let held = InGameAudioPause {
        scene_held: true,
        master_volume: 0x17ff,
    };
    timeline.submit_tick_state(2, 1.0, held);
    timeline.submit_tick_state(7, 2.0, InGameAudioPause::default());
    for _ in 0..2 {
        timeline.render_tick(&banks, &mut out)?;
        assert_eq!(timeline.in_game_pause(), InGameAudioPause::default());
    }
    let ramp = timeline.bgm_state().ramp();
    let register = timeline.bgm_state().register();
    assert!(ramp.running());
    assert_eq!(ramp.elapsed, 1.0);
    timeline.render_tick(&banks, &mut out)?;
    let checkpoint = timeline.checkpoint();
    for _ in 0..2 {
        for expected_tick in 3..7 {
            let report = timeline.render_tick(&banks, &mut out)?;
            assert_eq!(report.tick, expected_tick);
            assert_eq!(timeline.in_game_pause(), held);
            assert_eq!(timeline.bgm_state().ramp(), ramp);
            assert_eq!(timeline.bgm_state().register(), register);
            assert_eq!(timeline.clock().sample(), (expected_tick + 1) * 800);
        }
        timeline.render_tick(&banks, &mut out)?;
        assert_eq!(timeline.in_game_pause(), InGameAudioPause::default());
        assert_eq!(timeline.bgm_state().ramp().elapsed, 3.0);
        timeline.restore(&checkpoint)?;
        assert_eq!(timeline.clock().tick(), 3);
        assert_eq!(timeline.in_game_pause(), held);
        assert_eq!(timeline.bgm_state().ramp(), ramp);
    }
    Ok(())
}

#[test]
fn a_late_publication_cannot_change_another_runs_master() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![0; DEFAULT_BLOCK_FRAMES * 2];
    let held = InGameAudioPause {
        scene_held: true,
        master_volume: 0x17ff,
    };
    assert!(timeline.submit_tick_state(0, 1.0, held));
    timeline.render_tick(&banks, &mut out)?;
    assert!(!timeline.submit_tick_state(0, 1.0, InGameAudioPause::default()));
    timeline.render_tick(&banks, &mut out)?;
    assert_eq!(timeline.in_game_pause(), held);
    assert_eq!(timeline.clock().tick(), 2);
    Ok(())
}

#[test]
fn an_already_issued_bgm_request_is_retained_until_ee_admission_resumes() -> io::Result<()> {
    let banks = SeBankSet::new();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut out = vec![0; DEFAULT_BLOCK_FRAMES * 2];
    timeline.submit_tick_state(
        0,
        1.0,
        InGameAudioPause {
            scene_held: true,
            master_volume: 0x17ff,
        },
    );
    timeline.submit_tick_state(5, 1.0, InGameAudioPause::default());
    for (order, request) in [
        BgmRequest::Set(crate::bgm_schedule::BgmInfo {
            bank: 2,
            music: 25,
            volume: 25_000,
            ..Default::default()
        }),
        BgmRequest::Play { bank: 2 },
    ]
    .into_iter()
    .enumerate()
    {
        timeline.submit_bgm(ScheduledBgm {
            tick: 2,
            order,
            request,
        });
    }
    for tick in 0..5 {
        timeline.render_tick(&banks, &mut out)?;
        assert_eq!(timeline.bgm_state().playing(), -1);
        assert_eq!(timeline.bgm_state().pending().is_some(), tick >= 2);
    }
    timeline.render_tick(&banks, &mut out)?;
    assert_eq!(timeline.bgm_state().playing(), 2);
    assert!(timeline.bgm_state().pending().is_none());
    assert_eq!(timeline.diagnostics().bgm_music_unavailable, 1);
    Ok(())
}

#[test]
fn a_direct_bgm_volume_command_is_applied_without_advancing_a_held_fade() -> io::Result<()> {
    let mut schedule =
        crate::bgm_schedule::BgmSchedule::try_new(48_000, 60, 1).map_err(clock_error)?;
    for (order, request) in [
        BgmRequest::Set(crate::bgm_schedule::BgmInfo {
            bank: 2,
            music: 25,
            volume: 25_000,
            ..Default::default()
        }),
        BgmRequest::Play { bank: 2 },
    ]
    .into_iter()
    .enumerate()
    {
        schedule.submit(ScheduledBgm {
            tick: 0,
            order,
            request,
        });
    }
    schedule.tick(0, 1.0);
    schedule.submit(ScheduledBgm {
        tick: 1,
        order: 0,
        request: BgmRequest::Volume {
            bank: 2,
            volume: 8_000,
            time: 0,
        },
    });
    let held = schedule.tick_held(1);
    assert_eq!(
        held.volume,
        Some(crate::bgm_schedule::music_volume_register(8_000, 0x4000))
    );
    assert!(held.action.is_none());
    assert!(!schedule.state().ramp().running());
    Ok(())
}
