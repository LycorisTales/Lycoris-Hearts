use super::*;
use std::io;

#[test]
fn pause_push_precedes_fade_and_paused_play_emits_pop_once() {
    let mut state = BgmState::new();
    state.set_bgm(BgmInfo {
        bank: 2,
        music: 25,
        volume: 25_000,
        ..Default::default()
    });
    state.play_bgm(2);
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start { .. })
    ));
    state.pause_bgm(2, 3);
    let step = state.run(1.0);
    assert!(step.push);
    assert_eq!(step.action, Some(BgmAction::Stop { bank: 2, fade: 3 }));
    for _ in 0..6 {
        assert!(!state.run(1.0).push);
    }
    state.play_bgm(2);
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Pop { music: 25, .. })
    ));
    assert!(!state.bank(2).unwrap().paused);
    state.stop_bgm(2, 0);
    assert!(!state.run(1.0).push);
    state.run(1.0);
    state.play_bgm(2);
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start { music: 25, .. })
    ));
}

#[test]
fn native_fresh_start_model_follows_the_traced_ring_geometry() -> io::Result<()> {
    assert_eq!(
        NATIVE_SAC_FIRST_KEY_ON_BYTES / NATIVE_SAC_MIX_BLOCK_BYTES,
        12
    );
    assert_eq!(NATIVE_SAC_POST_KEY_ON_TAIL_BYTES, 0xb800);
    assert_eq!(NATIVE_SAC_FRESH_START_FRAMES, 24_064);
    assert_eq!(native_sac_fresh_start_frames(48_000), Ok(24_064));
    assert_eq!(native_sac_fresh_start_frames(24_000), Ok(12_032));
    Ok(())
}

#[test]
fn the_documented_script_volume_reaches_the_documented_header_gain() -> io::Result<()> {
    // Volume 25000 maps to 12500, then 12402 after the ramp. Initial control 32767 maps to 32511.
    assert_eq!(music_volume_register(25_000, MUSIC_MASTER_VOLUME), 12_500);
    assert_eq!(stream_header_gain(12_500, PLAYBACK_RAMP_TARGET), 12_402);
    assert_eq!(stream_header_gain(32_767, PLAYBACK_RAMP_TARGET), 32_511);
    // A full script volume reproduces the master exactly: the fixed-point
    // divide is `x / 32768` to within a ulp, and 16384 * 32767 / 32768
    // lands on 16384 rather than 16383.
    assert_eq!(
        music_volume_register(0x7fff, MUSIC_MASTER_VOLUME),
        MUSIC_MASTER_VOLUME
    );
    assert_eq!(music_volume_register(0, MUSIC_MASTER_VOLUME), 0);
    // During the ramp the header is smaller; 0 is not evidence the first
    // frame receives 0.
    assert_eq!(stream_header_gain(12_500, 0), 0);
    assert_eq!(stream_header_gain(12_500, 64), 6_250);
    Ok(())
}

#[test]
fn music_ids_index_disk_files_41_plus_n() -> io::Result<()> {
    assert_eq!(music_disk_index(0), None);
    assert_eq!(music_disk_index(25), Some(66));
    assert_eq!(music_disk_index(95), Some(136));
    assert_eq!(music_disk_index(134), Some(175));
    assert_eq!(music_disk_index(135), None);
    Ok(())
}

#[test]
fn command_70_to_73_unpack_as_their_handlers_do() -> io::Result<()> {
    // The 757/2 trace's own words.
    let set = BgmRequest::decode(0x70, 2, &[1_638_400_000, 0]);
    assert_eq!(
        set,
        Some(BgmRequest::Set(BgmInfo {
            bank: 2,
            music: 0,
            volume: 25_000,
            field_08: 0,
            field_0c: 0,
            flags: 0,
        }))
    );
    let set = BgmRequest::decode(0x70, 2, &[1_638_400_025, 0]);
    assert_eq!(
        set,
        Some(BgmRequest::Set(BgmInfo {
            bank: 2,
            music: 25,
            volume: 25_000,
            field_08: 0,
            field_0c: 0,
            flags: 0,
        }))
    );
    assert_eq!(
        BgmRequest::decode(0x71, 2, &[]),
        Some(BgmRequest::Play { bank: 2 })
    );
    assert_eq!(
        BgmRequest::decode(0x72, 2, &[15]),
        Some(BgmRequest::Stop { bank: 2, fade: 15 })
    );
    assert_eq!(
        BgmRequest::decode(0x72, 0x82, &[15]),
        Some(BgmRequest::Pause { bank: 2, fade: 15 })
    );
    assert_eq!(
        BgmRequest::decode(0x73, 1, &[0x0032_61a8]),
        Some(BgmRequest::Volume {
            bank: 1,
            volume: 25_000,
            time: 50,
        })
    );
    // Flags come from the argument's two high bits, not an operand.
    let Some(BgmRequest::Set(info)) = BgmRequest::decode(0x70, 0xc2, &[0, 0]) else {
        return Err(io::Error::other("set_bgm did not decode"));
    };
    assert_eq!(info.flags, 3);
    assert_eq!(BgmRequest::decode(0x75, 0, &[0]), None);
    assert_eq!(BgmRequest::decode(0x70, 0, &[]), None);
    Ok(())
}

#[test]
fn the_757_2_opening_starts_music_25_at_tick_20() -> io::Result<()> {
    let mut schedule =
        BgmSchedule::try_new(48_000, 60, 1).map_err(|error| io::Error::other(error.to_string()))?;
    let mut order = 0;
    let mut push = |schedule: &mut BgmSchedule, tick: u64, request: BgmRequest| {
        order += 1;
        schedule.submit(ScheduledBgm {
            tick,
            order,
            request,
        })
    };
    // The trace's five BGM commands, in its own order.
    for (tick, opcode, argument, operands) in [
        (3u64, 0x70u8, 2u8, vec![1_638_400_000i64, 0]),
        (3, 0x71, 2, vec![]),
        (19, 0x72, 2, vec![15]),
        (19, 0x70, 2, vec![1_638_400_025, 0]),
        (20, 0x71, 2, vec![]),
    ] {
        let request = BgmRequest::decode(opcode, argument, &operands)
            .ok_or_else(|| io::Error::other("trace command did not decode"))?;
        assert!(push(&mut schedule, tick, request).is_none());
    }
    let mut started = Vec::new();
    for tick in 0..40u64 {
        let step = schedule.tick(tick, 1.0);
        if let Some(action) = step.action {
            started.push((tick, action));
        }
    }
    assert_eq!(
        started,
        vec![
            // `play_bgm` on a bank whose staged music is 0 is a stop.
            (3, BgmAction::Stop { bank: 2, fade: 0 }),
            (
                20,
                BgmAction::Start {
                    bank: 2,
                    music: 25,
                    volume: 25_000,
                    flags: 0,
                }
            ),
        ]
    );
    assert_eq!(schedule.state().playing(), 2);
    assert!(schedule.state().bank2_owns());
    assert_eq!(schedule.state().register(), 12_500);
    assert!(schedule.late().is_empty());
    Ok(())
}

#[test]
fn the_two_play_bgm_guards_hold() -> io::Result<()> {
    let mut state = BgmState::new();
    state.set_bgm(BgmInfo {
        bank: 2,
        music: 35,
        volume: 25_000,
        ..BgmInfo::default()
    });
    state.play_bgm(2);
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start { music: 35, .. })
    ));
    // Guard 1: a repeated play on the playing bank does nothing.
    state.play_bgm(2);
    assert_eq!(state.run(1.0).action, None);
    // Guard 2: bank 2 owns the music, so bank 0 cannot take it.
    state.set_bgm(BgmInfo {
        bank: 0,
        music: 22,
        volume: 25_000,
        ..BgmInfo::default()
    });
    state.play_bgm(0);
    assert_eq!(state.run(1.0).action, None);
    assert_eq!(state.playing(), 2);
    Ok(())
}

#[test]
fn set_bgm_starts_a_track_by_itself_on_the_playing_bank() -> io::Result<()> {
    let mut state = BgmState::new();
    state.set_bgm(BgmInfo {
        bank: 2,
        music: 35,
        volume: 25_000,
        ..BgmInfo::default()
    });
    state.play_bgm(2);
    state.run(1.0);

    state.set_bgm(BgmInfo {
        bank: 2,
        music: 40,
        volume: 25_000,
        ..BgmInfo::default()
    });
    assert_eq!(
        state.run(1.0).action,
        Some(BgmAction::Stop { bank: 2, fade: 0 })
    );
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start { music: 40, .. })
    ));
    Ok(())
}

#[test]
fn repeating_the_same_set_and_play_does_not_restart_the_track() -> io::Result<()> {
    let mut state = BgmState::new();
    let info = BgmInfo {
        bank: 0,
        music: 41,
        volume: 25_000,
        field_08: 30,
        ..BgmInfo::default()
    };
    state.set_bgm(info);
    state.play_bgm(0);
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start { music: 41, .. })
    ));

    state.set_bgm(info);
    state.play_bgm(0);
    assert_eq!(state.run(1.0).action, None);
    assert_eq!(state.playing(), 0);
    Ok(())
}

#[test]
fn a_volume_ramp_walks_the_register_once_per_frame() -> io::Result<()> {
    let mut state = BgmState::new();
    state.set_bgm(BgmInfo {
        bank: 2,
        music: 35,
        volume: 25_000,
        ..BgmInfo::default()
    });
    state.play_bgm(2);
    state.run(1.0);
    assert_eq!(state.register(), 12_500);
    // Script 15's own fade: 25000 -> 0 over 50 frames.
    state.set_bgm_volume(2, 0, 50);
    let mut registers = Vec::new();
    for _ in 0..52 {
        registers.push(state.run(1.0).volume);
    }
    assert_eq!(registers.first().copied(), Some(Some(12_500)));
    // Frame 25 is half way: 25000 * 25/50 = 12500 script -> 6250 register.
    assert_eq!(registers.get(25).copied(), Some(Some(6_250)));
    assert_eq!(registers.get(50).copied(), Some(Some(0)));
    // The ramp retires on the frame that reaches the duration.
    assert_eq!(registers.get(51).copied(), Some(None));
    assert!(!state.ramp().running());

    state.set_bgm_volume(2, 25_000, 30);
    state.set_bgm_volume(2, 100, 30);
    assert_eq!(state.ramp().to, 25_000.0);
    Ok(())
}

#[test]
fn a_stop_fade_seeds_the_ramp_from_the_register_not_the_script_volume() -> io::Result<()> {
    let mut state = BgmState::new();
    state.set_bgm(BgmInfo {
        bank: 2,
        music: 35,
        volume: 25_000,
        ..BgmInfo::default()
    });
    state.play_bgm(2);
    state.run(1.0);
    state.stop_bgm(2, 10);
    let step = state.run(1.0);
    assert_eq!(step.action, Some(BgmAction::Stop { bank: 2, fade: 10 }));
    assert!(state.ramp().running());
    assert!(state.ramp().from_register);

    let first = state.run(1.0).volume;
    assert_eq!(
        first,
        Some(music_volume_register(12_500, MUSIC_MASTER_VOLUME))
    );
    // Native leaves +0x50 naming the old bank through states 1..3 and
    // clears it only when state 4 takes the music-zero branch.
    assert_eq!(state.playing(), 2);
    Ok(())
}

#[test]
fn a_late_bgm_request_is_reported_and_kept() -> io::Result<()> {
    let mut schedule =
        BgmSchedule::try_new(48_000, 60, 1).map_err(|error| io::Error::other(error.to_string()))?;
    schedule.tick(40, 1.0);
    let late = schedule.submit(ScheduledBgm {
        tick: 12,
        order: 0,
        request: BgmRequest::Stop { bank: 2, fade: 0 },
    });
    let late = late.ok_or_else(|| io::Error::other("late BGM request was not reported"))?;
    assert_eq!(late.behind, 28);
    assert_eq!(late.reached, 40);
    assert_eq!(schedule.late().len(), 1);
    assert_eq!(schedule.pending().len(), 1);
    assert_eq!(schedule.pending().first().map(|entry| entry.tick), Some(40));
    Ok(())
}
