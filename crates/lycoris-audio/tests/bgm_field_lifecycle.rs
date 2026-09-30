//! Source-shaped field BGM transitions from USA maps 740 and 754.

use lycoris_audio::bgm_schedule::{BgmAction, BgmInfo, BgmPending, BgmState};

fn info(music: u32, flags: u32) -> BgmInfo {
    BgmInfo {
        bank: 0,
        music,
        volume: 25_000,
        field_08: 30,
        field_0c: 0,
        flags,
    }
}

#[test]
fn repeated_map_740_day_night_selection_keeps_one_pending_replacement() {
    let mut state = BgmState::new();
    state.set_bgm(info(7, 0));
    state.play_bgm(0);
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start {
            bank: 0,
            music: 7,
            ..
        })
    ));

    let night = info(67, 2);
    state.set_bgm(night);
    state.play_bgm(0); // retail guard: bank 0 is already playing
    let pending = BgmPending {
        bank: 0,
        music: 67,
        volume: 25_000,
        field_08: 30,
        field_0c: 0,
        flags: 2,
    };
    assert_eq!(state.pending(), Some(pending));

    state.set_bgm(night);
    state.play_bgm(0);
    assert_eq!(state.pending(), Some(pending));
    assert_eq!(
        state.run(1.0).action,
        Some(BgmAction::Stop { bank: 0, fade: 30 })
    );
    assert_eq!(state.pending(), Some(pending));
    assert_eq!(state.playing(), 0);

    // State 2 retains the old stream for the complete authored fade. The Run
    // that writes the terminal zero still cannot start the replacement.
    let mut final_fade = None;
    for _ in 0..=30 {
        let step = state.run(1.0);
        assert_eq!(step.action, None);
        final_fade = step.volume;
    }
    assert_eq!(final_fade, Some(0));
    assert!(!state.ramp().running());

    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start {
            bank: 0,
            music: 67,
            flags: 2,
            ..
        })
    ));
    assert_eq!(state.playing(), 0);
    assert_eq!(state.bank(0).map(|bank| bank.music), Some(67));
}

/// USA map 754/file 960 script 0 explicitly selects music 0 with field_08 30
/// and plays bank 0. On the active outside bank this is the console's faded
/// stop request; it is not music 54 and it is not an absent-map inference.
#[test]
fn map_754_music_zero_request_stops_the_active_outside_bank_with_fade_30() {
    let mut state = BgmState::new();
    state.set_bgm(info(7, 2));
    state.play_bgm(0);
    let _ = state.run(1.0);

    state.set_bgm(info(0, 0));
    state.play_bgm(0); // repeated play is a no-op; SetBgm claimed pending
    assert_eq!(
        state.pending(),
        Some(BgmPending {
            bank: 0,
            music: 0,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 0,
        })
    );
    assert_eq!(
        state.run(1.0).action,
        Some(BgmAction::Stop { bank: 0, fade: 30 })
    );
    assert_eq!(state.playing(), 0);
    assert!(state.ramp().running());
    assert_eq!(state.ramp().duration, 30.0);
    for _ in 0..=30 {
        assert_eq!(state.run(1.0).action, None);
    }
    assert!(!state.ramp().running());
    assert_eq!(state.run(1.0).action, None);
    assert_eq!(state.playing(), -1);
    assert_eq!(state.pending(), None);
}

#[test]
fn replacement_pending_record_can_be_retargeted_without_restarting_its_fade() {
    let mut state = BgmState::new();
    state.set_bgm(info(7, 0));
    state.play_bgm(0);
    let _ = state.run(1.0);

    let mut first = info(67, 2);
    first.field_08 = 3;
    state.set_bgm(first);
    assert_eq!(
        state.run(1.0).action,
        Some(BgmAction::Stop { bank: 0, fade: 3 })
    );
    let _ = state.run(1.0);

    let mut retargeted = info(68, 2);
    retargeted.field_08 = 99;
    state.set_bgm(retargeted);
    assert_eq!(state.pending().map(|pending| pending.music), Some(68));
    assert_eq!(state.ramp().duration, 3.0);
    for _ in 0..=2 {
        assert_eq!(state.run(1.0).action, None);
    }
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start { music: 68, .. })
    ));
}

#[test]
fn stop_during_replacement_changes_the_one_pending_record_to_silence() {
    let mut state = BgmState::new();
    state.set_bgm(info(7, 0));
    state.play_bgm(0);
    let _ = state.run(1.0);

    let mut replacement = info(67, 2);
    replacement.field_08 = 3;
    state.set_bgm(replacement);
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Stop { .. })
    ));
    let _ = state.run(1.0);
    state.stop_bgm(0, 99);
    assert_eq!(state.pending().map(|pending| pending.music), Some(0));
    assert_eq!(state.ramp().duration, 3.0);
    for _ in 0..=2 {
        assert_eq!(state.run(1.0).action, None);
    }
    assert_eq!(state.run(1.0).action, None);
    assert_eq!(state.playing(), -1);
    assert_eq!(state.pending(), None);
}

#[test]
fn zero_duration_replacement_discards_an_unrelated_volume_ramp() {
    let mut state = BgmState::new();
    state.set_bgm(info(7, 0));
    state.play_bgm(0);
    let _ = state.run(1.0);
    state.set_bgm_volume(0, 10_000, 90);
    assert!(state.ramp().running());

    let mut replacement = info(67, 2);
    replacement.field_08 = 0;
    state.set_bgm(replacement);
    assert_eq!(
        state.run(1.0).action,
        Some(BgmAction::Stop { bank: 0, fade: 0 })
    );
    assert!(!state.ramp().running());
    assert!(matches!(
        state.run(1.0).action,
        Some(BgmAction::Start { music: 67, .. })
    ));
}
