use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::message::talk::slot;
use lycoris_engine::world::audio::{
    AudioRequestKind, Decoded, MAP_CHANGE_FADE_FRAMES, ScriptIdentity, VoiceChannelState, decode,
    map_change_stop_type_se, map_swap_stop_type_se, play_se_packed, stop_se_key, stop_type_se,
};
use std::io;

fn command(opcode: u8, argument: u8, operands: Vec<u32>) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: 0,
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: true,
        operands,
    }
}

fn stop(command: &DecodedCommand, identity: ScriptIdentity) -> (u32, u32, u32) {
    match decode(command, identity) {
        Decoded::Requests(requests) => match requests.first() {
            Some(AudioRequestKind::SeStop { key, mask, fade }) => (*key, *mask, *fade),
            other => panic!("0x76 decoded to {other:?}"),
        },
        other => panic!("0x76 decoded to {other:?}"),
    }
}

#[test]
fn the_base_key_is_word_zeros_middle_byte_and_the_class_the_argument_names() -> io::Result<()> {
    // `0x4x`: class 4, no low-byte mask.
    assert_eq!(
        stop_se_key(0x40, 0x0055_002d, 0, ScriptIdentity::default()),
        (0x4000_0055, 0x7000_0000)
    );

    assert_eq!(
        stop_se_key(0x41, 0x0055_002d, 0, ScriptIdentity::default()),
        (0x4000_0055, 0x7000_00ff)
    );

    assert_eq!(
        stop_se_key(0x50, 0, 0, ScriptIdentity::default()).0,
        0x5000_0000
    );

    assert_eq!(
        stop_se_key(0x20, 0, 0, ScriptIdentity::default()),
        (0, 0x7000_0000)
    );
    assert_eq!(
        stop_se_key(0xe0, 0, 0, ScriptIdentity::default()),
        (0, 0x7000_0000)
    );
    // The fade is the low halfword, whatever the class.
    assert_eq!(
        stop(
            &command(0x76, 0x40, vec![0x0055_002d]),
            ScriptIdentity::default()
        ),
        (0x4000_0055, 0x7000_0000, 45)
    );
    Ok(())
}

#[test]
fn class_fifteen_is_fadeout_all_se() -> io::Result<()> {
    assert_eq!(
        stop(
            &command(0x76, 0xf0, vec![0x0000_002d]),
            ScriptIdentity::default()
        ),
        (0, 0, 45)
    );
    // Even the low-byte argument cannot narrow it.
    assert_eq!(
        stop_se_key(0xf1, 0x00ff_0000, 0, ScriptIdentity::default()),
        (0, 0)
    );
    Ok(())
}

#[test]
fn class_one_mode_two_matches_the_identity_command_75_packs() -> io::Result<()> {
    let identity = ScriptIdentity {
        mode: 0x3,
        script: 0x2f7b,
    };

    let (key, mask) = stop_se_key(0x10, 0x0200_0000, 0, identity);
    assert_eq!(mask, 0x7fff_ff00);
    assert_eq!(key, 0x132f_7b00);
    // The same twenty bits `play_se_packed` writes. A play from this script
    // whose word 0 bits 21..23 are also 1 matches; bit 31 is outside the mask.
    let packed = play_se_packed(0x0020_0000, identity);
    assert_eq!(packed, 0x9000_0000 | 0x032f_7b00);
    assert_eq!(packed & mask, key & mask);
    // The same script under another class does not.
    assert_ne!(play_se_packed(0x0080_0000, identity) & mask, key & mask);

    let (key, mask) = stop_se_key(0x10, 0x0100_0000, 0x00f3_2f7b, identity);
    assert_eq!(mask, 0x7fff_ff00);
    assert_eq!(key, 0x132f_7b00);
    assert_eq!((key >> 8) & 0xf_ffff, 0x3_2f7b);

    // Modes 0 and 3 leave the mask at the class.
    assert_eq!(stop_se_key(0x10, 0, 0, identity).1, 0x7000_0000);
    assert_eq!(stop_se_key(0x10, 0x0300_0000, 0, identity).1, 0x7000_0000);
    Ok(())
}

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

/// 757/2's own words, which is where the class-4 stop's reach is decided:
/// every bank-9 play in that script carries class 1 and every bank-8 play
/// class 4.
#[test]
fn the_757_2_words_carry_the_classes_its_stops_name() -> io::Result<()> {
    let identity = ScriptIdentity::default();
    assert_eq!(
        play_se_packed(0x0029_0000, identity) & 0x7000_0000,
        0x1000_0000
    );
    assert_eq!(
        play_se_packed(0x0088_0000, identity) & 0x7000_0000,
        0x4000_0000
    );
    // Its three stops are `0x76` with argument 64 and a zero operand.
    assert_eq!(
        stop(&command(0x76, 64, vec![0]), identity),
        (0x4000_0000, 0x7000_0000, 0)
    );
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

/// `voice_slot_release_runs = 0` restores the body-only hold this port and the
/// legacy viewer both had, so the knob is a real off switch.
#[test]
fn a_zero_release_tail_is_the_body_only_hold() {
    let state = VoiceChannelState {
        alias: Some(10_101_002),
        started_tick: 0,
        ticks: 72,
        release_ticks: 0,
        elapsed: 0,
        counted_tick: None,
    };
    assert_eq!(state.slot_ticks(), 72);
    assert_eq!(
        state.is_playing_se(),
        slot::ALLOCATED,
        "with no load span the first Run is already the audible body"
    );
    let ended = VoiceChannelState {
        elapsed: 72,
        ..state
    };
    assert_eq!(ended.is_playing_se(), slot::FREE);
}

#[test]
fn a_cut_during_playback_frees_the_record() {
    let state = VoiceChannelState {
        alias: None,
        started_tick: 645,
        ticks: 233,
        release_ticks: 12,
        elapsed: 4,
        counted_tick: None,
    };
    assert_eq!(state.is_playing_se(), slot::FREE);
    assert!(!state.playing());
}
