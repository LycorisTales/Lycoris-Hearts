use lycoris_engine::message::talk::slot;
use lycoris_engine::world::audio::{
    AudioRequestKind, MAP_CHANGE_FADE_FRAMES, ScriptIdentity, VoiceChannelState,
    map_change_stop_type_se, map_swap_stop_type_se, play_se_packed, stop_se_key, stop_type_se,
};
use std::io;

#[test]
fn class_three_matches_a_concrete_character_and_widens_to_the_class_otherwise() -> io::Result<()> {
    let (key, mask) = stop_se_key(0x30, 0x0100_0000, 0x0002_0101, ScriptIdentity::default());
    assert_eq!(mask, 0x7fff_ff00);
    assert_eq!(key & 0x7000_0000, 0x3000_0000);
    assert_eq!((key >> 8) & 0xf_ffff, (2 << 13) | 0x0101);

    let (key, mask) = stop_se_key(0x30, 0x0100_0000, 0x26ac, ScriptIdentity::default());
    assert_eq!(mask, 0x7000_0000);
    assert_eq!(key, 0x3000_0000);

    assert_eq!(
        stop_se_key(0x30, 0x0100_0000, 0, ScriptIdentity::default()).1,
        0x7000_0000
    );
    // Mode 2 reads two `SCR_DATA` halfwords this decode is not handed.
    assert_eq!(
        stop_se_key(0x30, 0x0200_0000, 0, ScriptIdentity::default()).1,
        0x7000_0000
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
fn the_prepared_voice_slot_answers_one_through_body_and_release_then_zero() {
    let mut state = VoiceChannelState {
        alias: Some(10_101_001),
        started_tick: 645,
        ticks: 233,
        release_ticks: 12,
        elapsed: 0,
        counted_tick: None,
    };
    assert_eq!(
        state.slot_ticks(),
        245,
        "the record is allocated 12 + 233 Runs"
    );
    assert_eq!(state.remaining(), 245);
    for elapsed in 0..233 {
        state.elapsed = elapsed;
        assert_eq!(state.is_playing_se(), slot::ALLOCATED, "Run {elapsed}");
        assert!(state.playing() && state.audible());
    }
    for elapsed in 233..245 {
        state.elapsed = elapsed;
        assert_eq!(state.is_playing_se(), slot::ALLOCATED, "Run {elapsed}");
        assert!(state.playing() && !state.audible());
    }
    state.elapsed = 245;
    assert_eq!(state.is_playing_se(), slot::FREE);
    assert!(!state.playing() && !state.audible());
    assert_eq!(state.remaining(), 0);
}
