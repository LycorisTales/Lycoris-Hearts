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
    timeline.arm_secondary_voice_lane(0);
    assert!(timeline.secondary_voice_lane());
    let banks = SeBankSet::new();
    let mut first = vec![7i16; 128];
    let mut second = vec![9i16; 128];
    let report = timeline.render_tick_dual(&banks, &mut first, [Some(&mut second), None, None])?;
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
    let report = timeline.render_tick_dual(&banks, &mut first, [Some(&mut second), None, None])?;
    assert_eq!(report.frames, 64);
    assert_eq!(first, second);
    let (started, unavailable) = timeline.secondary_voice_counts(0);
    assert_eq!((started, unavailable), (0, 1));
    assert_eq!(timeline.secondary_voice_alias(0), None);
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
    assert_eq!(timeline.secondary_voice_counts(0), (0, 0));
    let banks = SeBankSet::new();
    let mut plain = vec![0i16; 128];
    let mut dual = vec![0i16; 128];
    timeline.render_tick(&banks, &mut plain)?;
    let mut other = AudioTimeline::try_new(48_000, 60, 1, 64)
        .map_err(|error| io::Error::other(error.to_string()))?;
    // `render_tick_dual` with no second output is `render_tick`.
    other.render_tick_dual(&banks, &mut dual, Default::default())?;
    assert_eq!(plain, dual);
    // Arming twice keeps one lane and one library.
    let mut armed = AudioTimeline::try_new(48_000, 60, 1, 64)
        .map_err(|error| io::Error::other(error.to_string()))?;
    armed.arm_secondary_voice_lane(0).insert(1, vec![0u8; 4]);
    assert_eq!(armed.arm_secondary_voice_lane(0).len(), 1);
    Ok(())
}

use crate::bgm_schedule::BgmRequest;
use crate::sequencer::SeParams;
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
    timeline.arm_secondary_voice_lane(0).insert(
        alias,
        crate::voice_schedule::tests::looping_container([0x31, 0x43, 0x65]),
    );
}

/// Each recording lane plays its own container for the same alias over the
/// one shared SE and BGM block: a lane holding the main container renders the
/// main mix exactly, and an unarmed lane's block is left untouched.
#[test]
fn recording_lanes_play_their_own_containers_over_shared_se_and_bgm() -> io::Result<()> {
    let mut timeline = voice_timeline()?;
    let main = [0x77, 0x25, 0xb3];
    let alias = fixture_voice(1, 0).alias;
    timeline
        .voice_library_mut()
        .insert(alias, crate::voice_schedule::tests::looping_container(main));
    timeline.arm_secondary_voice_lane(0).insert(
        alias,
        crate::voice_schedule::tests::looping_container([0x31, 0x43, 0x65]),
    );
    timeline
        .arm_secondary_voice_lane(1)
        .insert(alias, crate::voice_schedule::tests::looping_container(main));
    assert!(!timeline.secondary_voice_lane_armed(2));
    timeline.submit_voice(ScheduledVoice {
        tick: 0,
        order: 0,
        request: fixture_voice(1, 0x2000_0001),
    });
    let mut first = vec![0; 1600];
    let mut lane0 = vec![0; 1600];
    let mut lane1 = vec![0; 1600];
    let mut lane2 = vec![9; 1600];
    timeline.render_tick_dual(
        &SeBankSet::new(),
        &mut first,
        [
            Some(lane0.as_mut_slice()),
            Some(lane1.as_mut_slice()),
            Some(lane2.as_mut_slice()),
        ],
    )?;
    assert!(lane0.iter().any(|sample| *sample != 0));
    assert_ne!(lane0, lane1, "different containers give different voices");
    assert_eq!(
        lane1, first,
        "the main container over the shared SE and BGM"
    );
    assert!(lane2.iter().all(|sample| *sample == 9));
    assert_eq!(timeline.secondary_voice_counts(0), (1, 0));
    assert_eq!(timeline.secondary_voice_counts(1), (1, 0));
    assert_eq!(timeline.secondary_voice_counts(2), (0, 0));
    Ok(())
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
        timeline.render_tick_dual(
            &SeBankSet::new(),
            &mut first,
            [Some(&mut second), None, None],
        )?;
        assert!(first.iter().any(|sample| *sample != 0));
        assert!(second.iter().any(|sample| *sample != 0));
        let state = timeline.voice_future_inspection();
        for lane in [&state.primary, state.secondary[0].as_ref().unwrap()] {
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
        timeline.render_tick_dual(&banks, &mut first, [Some(&mut second), None, None])?;
    }
    let before = timeline.voice_future_inspection();
    assert_eq!(before.pending.len(), 2);
    assert_eq!(before.primary.sources.len(), 2);
    assert_eq!(before.secondary[0].as_ref().unwrap().sources.len(), 2);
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
        timeline.render_tick_dual(&banks, &mut first, [Some(&mut second), None, None])?;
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
        .arm_secondary_voice_lane(0)
        .insert(third.alias, vec![0; 8]);
    timeline.restore(&checkpoint)?;
    assert_eq!(timeline.voice_future_inspection(), before);
    for (expected_first, expected_second, expected_state) in expected {
        timeline.render_tick_dual(&banks, &mut first, [Some(&mut second), None, None])?;
        assert_eq!(first, expected_first);
        assert_eq!(second, expected_second);
        assert_eq!(timeline.voice_future_inspection(), expected_state);
    }
    Ok(())
}

fn clock_error(error: ClockError) -> io::Error {
    io::Error::other(error.to_string())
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
