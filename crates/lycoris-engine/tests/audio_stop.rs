use lycoris_engine::message::talk::slot;
use lycoris_engine::world::audio::{
    AudioRequestKind, MAP_CHANGE_FADE_FRAMES, ScriptIdentity, VoiceChannelState,
    map_change_stop_type_se, map_swap_stop_type_se, play_se_packed, stop_se_character_word,
    stop_se_key, stop_type_se,
};
use std::io;

/// Command 0x76: class-3 modes 1 and 2 always narrow to the
/// resolved character; modes 0 and 3 keep the class mask.
#[test]
fn class_three_modes_one_and_two_always_narrow_to_one_character() -> io::Result<()> {
    assert_eq!(
        stop_se_character_word(0x30, 0x0100_0000, 0x0002_0101, (5, 0)),
        Some((0x0101, 2))
    );
    assert_eq!(
        stop_se_character_word(0x30, 0x0200_0000, 0x0002_0101, (5, 1)),
        Some((5, 1))
    );
    assert_eq!(stop_se_character_word(0x30, 0, 0x0002_0101, (5, 1)), None);
    let resolved = ScriptIdentity {
        stop_character: Some((0x0101, 2)),
        ..ScriptIdentity::default()
    };
    let (key, mask) = stop_se_key(0x30, 0x0100_0000, 0x0002_0101, resolved);
    assert_eq!(mask, 0x7fff_ff00);
    assert_eq!(key, 0x3000_0000 | (((2 << 13) | 0x0101) << 8));

    // A resolved number 0 still narrows, to character (0, 0).
    let zero = ScriptIdentity {
        stop_character: Some((0, 0)),
        ..ScriptIdentity::default()
    };
    assert_eq!(
        stop_se_key(0x30, 0x0200_0000, 0, zero),
        (0x3000_0000, 0x7fff_ff00)
    );
    assert_eq!(
        stop_se_key(0x30, 0, 0, ScriptIdentity::default()),
        (0x3000_0000, 0x7000_0000)
    );
    // Class 1 mode 1 reloads its key from word 1: word 0's byte goes.
    assert_eq!(
        stop_se_key(0x11, 0x0142_0000, 0x0003_0004, ScriptIdentity::default()),
        (0x1000_0000 | (0x0003_0004 << 8), 0x7fff_ffff)
    );
    Ok(())
}

#[test]
fn stop_type_se_is_a_class_masked_stop_and_the_map_change_uses_it() -> io::Result<()> {
    assert_eq!(
        stop_type_se(4, 45),
        AudioRequestKind::SeStop {
            key: 0x4000_0000,
            mask: 0x7000_0000,
            fade: 45
        }
    );

    assert_eq!(MAP_CHANGE_FADE_FRAMES, 45);
    assert_eq!(
        map_change_stop_type_se(),
        [stop_type_se(4, 45), stop_type_se(3, 45)]
    );

    assert_eq!(
        map_swap_stop_type_se(),
        [
            stop_type_se(0, 0),
            stop_type_se(1, 0),
            stop_type_se(4, 0),
            stop_type_se(3, 0),
        ]
    );
    // A class-4 map stop takes a class-4 play and leaves a class-1 one.
    let class_four = play_se_packed(0x0088_0000, ScriptIdentity::default());
    let class_one = play_se_packed(0x0029_0000, ScriptIdentity::default());
    let AudioRequestKind::SeStop { key, mask, .. } = stop_type_se(4, 45) else {
        panic!("stop_type_se is not an SeStop");
    };
    assert_eq!(class_four & mask, key);
    assert_ne!(class_one & mask, key);
    Ok(())
}

#[test]
fn the_voice_slot_answers_loading_through_the_read_then_one_through_the_body() {
    let mut state = VoiceChannelState {
        alias: Some(10_101_001),
        started_tick: 645,
        ticks: 233,
        release_ticks: 0,
        load_ticks: 12,
        ..VoiceChannelState::default()
    };
    assert_eq!(
        state.slot_ticks(),
        245,
        "the record is allocated 12 + 233 Runs"
    );
    assert_eq!(state.remaining(), 245);
    for elapsed in 0..12 {
        state.elapsed = elapsed;
        assert_eq!(state.is_playing_se(), slot::LOADING, "Run {elapsed}");
        assert!(state.playing() && !state.audible());
    }
    for elapsed in 12..245 {
        state.elapsed = elapsed;
        assert_eq!(state.is_playing_se(), slot::ALLOCATED, "Run {elapsed}");
        assert!(state.playing() && state.audible());
        assert_eq!(state.body_position(), elapsed - 12);
    }
    state.elapsed = 245;
    assert_eq!(state.is_playing_se(), slot::FREE);
    assert!(!state.playing() && !state.audible());
    assert_eq!(state.remaining(), 0);
}
