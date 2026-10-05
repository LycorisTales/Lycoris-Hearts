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

fn voice_timeline() -> io::Result<AudioTimeline<'static>> {
    AudioTimeline::try_new(48_000, 60, 1, 800).map_err(clock_error)
}

fn fixture_voice(page: u32, key: u32) -> crate::voice_schedule::VoiceRequest {
    let mut request = crate::voice_schedule::VoiceRequest::new(1, page).unwrap();
    request.key = key;
    request
}

fn prepare_dual(timeline: &mut AudioTimeline<'_>, page: u32) {
    let alias = fixture_voice(page, 0).alias;
    timeline.voice_library_mut().insert(
        alias,
        crate::voice_schedule::tests::looping_container([0x77, 0x25, 0xb3]),
    );
    timeline.arm_secondary_voice_lane().insert(
        alias,
        crate::voice_schedule::tests::looping_container([0x31, 0x43, 0x65]),
    );
}

#[test]
fn same_tick_voice_play_and_stop_use_producer_order_in_both_lanes() -> io::Result<()> {
    for play_first in [true, false] {
        let mut timeline = voice_timeline()?;
        prepare_dual(&mut timeline, 1);
        let play = ScheduledVoice {
            tick: 0,
            order: usize::from(!play_first),
            request: fixture_voice(1, 0x2123_4567),
        };
        let stop = ScheduledRequest {
            tick: 0,
            order: usize::from(play_first),
            request: AudioRequest::StopSe {
                key: 0x2123_4567,
                mask: 0x7fff_ffff,
                fade: 6,
            },
        };
        // Submission order deliberately differs from producer order.
        timeline.submit_se(stop);
        timeline.submit_voice(play);
        let mut first = vec![0; 1600];
        let mut second = vec![0; 1600];
        timeline.render_tick_dual(&SeBankSet::new(), &mut first, Some(&mut second))?;
        assert!(first.iter().any(|sample| *sample != 0));
        assert!(second.iter().any(|sample| *sample != 0));
        let state = timeline.voice_future_inspection();
        for lane in [&state.primary, state.secondary.as_ref().unwrap()] {
            assert_eq!(lane.admissions[0].key, 0x2123_4567);
            assert_eq!(lane.sequences[0].1.key, 0xa123_4567);
            assert_eq!(
                lane.sequences[0].1.volume,
                if play_first { 106 } else { 127 }
            );
            assert_eq!(lane.sequences[0].1.stopping, play_first);
        }
    }
    Ok(())
}

#[test]
fn dual_pending_source_and_fade_checkpoint_restore_exact_future_and_pcm() -> io::Result<()> {
    let mut timeline = voice_timeline()?;
    for page in 1..=3 {
        prepare_dual(&mut timeline, page);
    }
    timeline.submit_voice(ScheduledVoice {
        tick: 0,
        order: 0,
        request: fixture_voice(1, 0x2000_0001),
    });
    timeline.submit_se(ScheduledRequest {
        tick: 1,
        order: 0,
        request: AudioRequest::StopSe {
            key: 0x2000_0001,
            mask: 0x7fff_ffff,
            fade: 6,
        },
    });
    timeline.submit_voice(ScheduledVoice {
        tick: 1,
        order: 1,
        request: fixture_voice(2, 0x2000_0002),
    });
    timeline.submit_se(ScheduledRequest {
        tick: 4,
        order: 0,
        request: AudioRequest::StopSe {
            key: 0x2000_0002,
            mask: 0x7fff_ffff,
            fade: 6,
        },
    });
    let mut third = fixture_voice(3, 0x2000_0003);
    third.params = SeParams {
        p5: 19,
        p6: 87,
        p7: 21,
        p8: -7,
    };
    timeline.submit_voice(ScheduledVoice {
        tick: 4,
        order: 1,
        request: third,
    });
    let banks = SeBankSet::new();
    let mut first = vec![0; 1600];
    let mut second = vec![0; 1600];
    for _ in 0..2 {
        timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
    }
    let before = timeline.voice_future_inspection();
    assert_eq!(before.pending.len(), 2);
    assert_eq!(before.primary.sources.len(), 2);
    assert_eq!(before.secondary.as_ref().unwrap().sources.len(), 2);
    assert!(
        before
            .primary
            .sequences
            .iter()
            .any(|(_, info)| info.stopping && info.volume == 106)
    );
    let checkpoint = timeline.checkpoint();
    let mut expected = Vec::new();
    for _ in 0..12 {
        timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
        expected.push((
            first.clone(),
            second.clone(),
            timeline.voice_future_inspection(),
        ));
    }
    // Later cache preparation must not replace a checkpoint's already prepared
    // pending source on either lane.
    timeline.voice_library_mut().insert(third.alias, vec![0; 8]);
    timeline
        .arm_secondary_voice_lane()
        .insert(third.alias, vec![0; 8]);
    timeline.restore(&checkpoint)?;
    assert_eq!(timeline.voice_future_inspection(), before);
    for (expected_first, expected_second, expected_state) in expected {
        timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
        assert_eq!(first, expected_first);
        assert_eq!(second, expected_second);
        assert_eq!(timeline.voice_future_inspection(), expected_state);
    }
    Ok(())
}

#[test]
fn host_hold_advances_existing_fades_without_consuming_pending_operations() -> io::Result<()> {
    let mut timeline = voice_timeline()?;
    prepare_dual(&mut timeline, 1);
    prepare_dual(&mut timeline, 2);
    timeline.submit_voice(ScheduledVoice {
        tick: 0,
        order: 0,
        request: fixture_voice(1, 0x2000_0001),
    });
    timeline.submit_se(ScheduledRequest {
        tick: 1,
        order: 0,
        request: AudioRequest::StopSe {
            key: 0x2000_0000,
            mask: 0x7000_0000,
            fade: 6,
        },
    });
    timeline.submit_voice(ScheduledVoice {
        tick: 2,
        order: 0,
        request: fixture_voice(2, 0x2000_0002),
    });
    let mut first = vec![0; 1600];
    let mut second = vec![0; 1600];
    let banks = SeBankSet::new();
    for _ in 0..2 {
        timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
    }
    let pending = timeline.voice_future_inspection().pending;
    for volume in [85, 64, 43, 22, 0] {
        timeline.render_host_hold_dual(&banks, &mut first, Some(&mut second))?;
        let state = timeline.voice_future_inspection();
        assert_eq!(state.next_tick, 2);
        assert_eq!(state.pending, pending);
        assert_eq!(state.primary.sequences[0].1.volume, volume);
        assert_eq!(
            state.secondary.as_ref().unwrap().sequences[0].1.volume,
            volume
        );
    }
    timeline.render_host_hold_dual(&banks, &mut first, Some(&mut second))?;
    let state = timeline.voice_future_inspection();
    assert!(state.primary.sources.is_empty());
    assert!(state.secondary.as_ref().unwrap().sources.is_empty());
    assert_eq!(state.pending, pending);
    timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
    assert_eq!(timeline.voices().current().unwrap().alias, 1002);
    Ok(())
}

#[test]
fn unavailable_secondary_successor_keeps_its_outgoing_tail() -> io::Result<()> {
    for malformed in [false, true] {
        let mut timeline = voice_timeline()?;
        prepare_dual(&mut timeline, 1);
        timeline.voice_library_mut().insert(
            1002,
            crate::voice_schedule::tests::looping_container([0x22, 0x35, 0x46]),
        );
        if malformed {
            timeline.arm_secondary_voice_lane().insert(1002, vec![0; 8]);
        }
        timeline.submit_voice(ScheduledVoice {
            tick: 0,
            order: 0,
            request: fixture_voice(1, 0x2000_0001),
        });
        timeline.submit_se(ScheduledRequest {
            tick: 1,
            order: 0,
            request: AudioRequest::StopSe {
                key: 0x2000_0000,
                mask: 0x7000_0000,
                fade: 6,
            },
        });
        timeline.submit_voice(ScheduledVoice {
            tick: 1,
            order: 1,
            request: fixture_voice(2, 0x2000_0002),
        });
        let mut first = vec![0; 1600];
        let mut second = vec![0; 1600];
        let banks = SeBankSet::new();
        timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
        for volume in [106, 85, 64, 43, 22, 0] {
            timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
            let state = timeline.voice_future_inspection();
            let secondary = state.secondary.as_ref().unwrap();
            assert_eq!(secondary.sequences[0].1.volume, volume);
            assert_eq!(secondary.sources.len(), 1);
            if volume > 0 {
                assert!(second.iter().any(|sample| *sample != 0));
            }
        }
        timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
        assert!(
            timeline
                .voice_future_inspection()
                .secondary
                .unwrap()
                .sources
                .is_empty()
        );
        assert!(second.iter().all(|sample| *sample == 0));
        assert!(first.iter().any(|sample| *sample != 0));
    }
    Ok(())
}

#[test]
fn voice_future_hash_covers_full_pending_keys_params_sources_and_epoch_normalization()
-> io::Result<()> {
    let mut baseline = voice_timeline()?;
    prepare_dual(&mut baseline, 1);
    let request = fixture_voice(1, 0x2123_4567);
    let stamp = VoiceProducerStamp {
        tick: 3,
        order: 5,
        generation: 7,
        serial: 10,
    };
    baseline.submit_voice_stamped(
        ScheduledVoice {
            tick: 4,
            order: 5,
            request,
        },
        stamp,
    );
    let digest = baseline.voice_future_digest();
    let mut normalized = voice_timeline()?;
    prepare_dual(&mut normalized, 1);
    normalized.submit_voice_stamped(
        ScheduledVoice {
            tick: 4,
            order: 5,
            request,
        },
        VoiceProducerStamp {
            generation: 88,
            serial: 9000,
            ..stamp
        },
    );
    assert_eq!(normalized.voice_future_digest(), digest);
    assert_ne!(
        normalized.voice_future_inspection().pending,
        baseline.voice_future_inspection().pending
    );
    let checkpoint = baseline.checkpoint();
    baseline
        .voice_library_mut()
        .insert(request.alias, vec![0; 8]);
    assert_ne!(baseline.voice_future_digest(), digest);
    baseline.restore(&checkpoint)?;
    assert_eq!(baseline.voice_future_digest(), digest);
    for changed in 0..5 {
        let mut timeline = voice_timeline()?;
        prepare_dual(&mut timeline, 1);
        let mut altered = request;
        match changed {
            0 => altered.key ^= 1,
            1 => altered.params.p5 += 1,
            2 => altered.params.p6 -= 1,
            3 => altered.params.p7 -= 1,
            _ => altered.params.p8 += 1,
        }
        timeline.submit_voice_stamped(
            ScheduledVoice {
                tick: 4,
                order: 5,
                request: altered,
            },
            stamp,
        );
        assert_ne!(
            timeline.voice_future_digest(),
            digest,
            "field {changed} is part of the pending future"
        );
    }
    Ok(())
}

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

#[test]
fn qualified_source_sound_consumes_one_mix_without_legacy_dialogue_or_se_restart() -> io::Result<()>
{
    let mut timeline = voice_timeline()?;
    timeline.arm_secondary_voice_lane();
    timeline.submit_voice(ScheduledVoice {
        tick: 0,
        order: 0,
        request: fixture_voice(1, 0x2000_0001),
    });
    timeline.submit_se(ScheduledRequest {
        tick: 0,
        order: 1,
        request: AudioRequest::StopSe {
            key: 0,
            mask: 0,
            fade: 0,
        },
    });
    let first = crate::bgm_output::tests::sound_batch(1, 1, 1, [17, -23], Some([29, -31]));
    timeline.commit_bgm(&first, 1)?;
    let banks = SeBankSet::new();
    let mut primary = vec![0; 1600];
    let mut alternate = primary.clone();
    let report = timeline.render_tick_dual(&banks, &mut primary, Some(&mut alternate))?;
    assert_eq!((report.se.sounding, report.voice.sounding), (2, 1));
    // Canonical source PCM still passes through the native0x3FFF master.
    // The signed multiply shifts positive samples down by one at this gain.
    assert!(primary.chunks_exact(2).all(|pair| pair == [16, -23]));
    assert!(alternate.chunks_exact(2).all(|pair| pair == [28, -31]));
    assert_eq!(timeline.secondary_voice_counts(), (0, 0));
    assert_eq!(timeline.se_synth().playing(), 0);
    assert!(timeline.se_events().is_empty());
    assert_eq!(timeline.positions().voice_alias, None);
    assert!(timeline.take_reports().is_empty());
    let before = timeline.checkpoint();
    let digest = (
        timeline.voice_future_digest(),
        timeline.bgm_consumer_inspection(),
    );
    assert_eq!(
        timeline
            .render_tick(&banks, &mut primary)
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        (
            timeline.voice_future_digest(),
            timeline.bgm_consumer_inspection()
        ),
        digest
    );
    timeline.commit_bgm(
        &crate::bgm_output::tests::sound_batch(1, 2, 1, [41, -43], Some([47, -53])),
        1,
    )?;
    let held_clock = timeline.clock();
    timeline.render_host_hold_dual(&banks, &mut primary, Some(&mut alternate))?;
    assert_eq!(timeline.clock(), held_clock);
    assert!(primary.chunks_exact(2).all(|pair| pair == [40, -43]));
    assert!(alternate.chunks_exact(2).all(|pair| pair == [46, -53]));
    let future = (
        timeline.voice_future_digest(),
        timeline.bgm_consumer_inspection(),
    );
    timeline.restore(&before)?;
    timeline.commit_bgm(
        &crate::bgm_output::tests::sound_batch(1, 2, 1, [41, -43], Some([47, -53])),
        1,
    )?;
    timeline.render_host_hold_dual(&banks, &mut primary, Some(&mut alternate))?;
    assert_eq!(
        (
            timeline.voice_future_digest(),
            timeline.bgm_consumer_inspection()
        ),
        future
    );
    Ok(())
}

#[test]
fn silent_source_reconstruction_replays_provenance_then_resumes_credited_output() -> io::Result<()>
{
    let mut timeline = voice_timeline()?;
    timeline.arm_secondary_voice_lane();
    timeline.begin_bgm_reconstruction(2, 1)?;
    timeline.commit_bgm(
        &crate::bgm_output::tests::sound_batch(2, 1, 1, [17, -23], Some([29, -31])),
        2,
    )?;
    let banks = SeBankSet::new();
    let mut primary = vec![99; 1600];
    let mut alternate = primary.clone();
    timeline.render_tick_dual(&banks, &mut primary, Some(&mut alternate))?;
    assert!(primary.iter().chain(&alternate).all(|sample| *sample == 0));
    let cut = timeline.bgm_consumer_inspection().unwrap().cut;
    timeline.finish_bgm_reconstruction(2, cut)?;
    timeline.commit_bgm(
        &crate::bgm_output::tests::sound_batch(2, 2, 2, [41, -43], Some([47, -53])),
        2,
    )?;
    timeline.render_tick_dual(&banks, &mut primary, Some(&mut alternate))?;
    assert!(primary.chunks_exact(2).all(|pair| pair == [40, -43]));
    assert!(alternate.chunks_exact(2).all(|pair| pair == [46, -53]));
    assert_eq!(timeline.clock().tick(), 2);
    Ok(())
}

#[test]
fn detached_native_sound_refuses_both_render_paths_before_any_state_or_pcm_advances()
-> io::Result<()> {
    use crate::bgm_output::tests::{sound_batch, span};
    use crate::bgm_output::{BgmDeliveryDisposition, BgmDeliveryOverrunReason};

    // Both an explicit producer detach and a consumer capacity refusal can
    // arrive after the worker's earlier delivery check. Retained full blocks
    // must not make either fault eligible for a partial combined-bus render.
    for capacity in [false, true] {
        let mut timeline = voice_timeline()?;
        timeline.arm_secondary_voice_lane();
        timeline.submit_voice(ScheduledVoice {
            tick: 0,
            order: 0,
            request: fixture_voice(1, 0x2000_0001),
        });
        timeline.submit_se(ScheduledRequest {
            tick: 0,
            order: 1,
            request: AudioRequest::StopSe {
                key: 0,
                mask: 0,
                fade: 0,
            },
        });
        let retained = if capacity { 4 } else { 1 };
        for serial in 1..=retained {
            let mut batch = sound_batch(1, serial, 1, [17, -23], Some([29, -31]));
            batch.output = vec![span(1, serial, 1, serial, 800)].into();
            assert_eq!(
                timeline.commit_bgm(&batch, 1)?.disposition,
                BgmDeliveryDisposition::Accepted
            );
        }
        assert!(timeline.native_bgm_ready_for_render());
        let reason = if capacity {
            let mut next = sound_batch(1, 5, 1, [41, -43], Some([47, -53]));
            next.output = vec![span(1, 5, 1, 5, 800)].into();
            assert_eq!(
                timeline.commit_bgm(&next, 1)?.disposition,
                BgmDeliveryDisposition::DeliveryOverrun
            );
            BgmDeliveryOverrunReason::Capacity
        } else {
            let cut = timeline.bgm_consumer_inspection().unwrap().cut;
            timeline.detach_bgm_delivery(1, cut)?;
            BgmDeliveryOverrunReason::ProducerDetached
        };
        assert_eq!(
            timeline
                .bgm_consumer_probe()
                .unwrap()
                .overrun
                .unwrap()
                .reason,
            reason
        );
        assert!(!timeline.native_bgm_ready_for_render());
        let before = (
            timeline.clock(),
            timeline.voice_future_digest(),
            timeline.bgm_consumer_inspection(),
        );
        let banks = SeBankSet::new();
        let mut primary = vec![99; 1600];
        let mut alternate = vec![77; 1600];
        for held in [false, true] {
            let result = if held {
                timeline.render_host_hold_dual(&banks, &mut primary, Some(&mut alternate))
            } else {
                timeline.render_tick_dual(&banks, &mut primary, Some(&mut alternate))
            };
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
            assert_eq!(
                (
                    timeline.clock(),
                    timeline.voice_future_digest(),
                    timeline.bgm_consumer_inspection()
                ),
                before
            );
            assert!(primary.iter().all(|sample| *sample == 99));
            assert!(alternate.iter().all(|sample| *sample == 77));
        }
    }

    // Preserve the existing music-only transport's detached-silence contract.
    let mut legacy = voice_timeline()?;
    let batch = crate::bgm_output::tests::batch(1, 1, 1, vec![span(1, 1, 1, 1, 800)]);
    legacy.commit_bgm(&batch, 1)?;
    let cut = legacy.bgm_consumer_inspection().unwrap().cut;
    legacy.detach_bgm_delivery(1, cut)?;
    assert!(!legacy.native_sound_delivery());
    assert!(legacy.native_bgm_ready_for_render());
    Ok(())
}
