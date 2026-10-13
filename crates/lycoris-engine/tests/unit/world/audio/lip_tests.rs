use super::*;
use crate::message::talk::VoiceSink;

struct NoAssets;
impl super::super::EventAssets for NoAssets {}

#[test]
fn evd_class_stops_publish_for_the_physical_voice_schedule() {
    let mut world = super::super::World::new(
        lycoris_core::GameBuild::Debug,
        super::super::PlaybackPolicy::default(),
    );
    world.audio.voice_key = 7;
    world.push_audio_request(stop_type_se(2, 6));
    assert!(
        world.accuracy_fault.is_none(),
        "no active voice is a native no-op"
    );
    world.audio.voice = VoiceChannelState {
        alias: Some(1001),
        ticks: 10,
        ..VoiceChannelState::default()
    };
    world.push_audio_request(stop_type_se(3, 6));
    assert!(
        world.accuracy_fault.is_none(),
        "another class leaves voice alone"
    );
    world.push_audio_request(stop_type_se(2, 6));
    assert!(world.accuracy_fault.is_none());
    assert_eq!(world.audio_requests.len(), 3);
    assert_eq!(world.audio_requests[2].kind, stop_type_se(2, 6));
}

#[test]
fn dialogue_stop_is_unconditional_and_keeps_publication_order() {
    let mut state = AudioState::default();
    state.voice_base_word = Some(1);
    let mut assets = NoAssets;
    let mut requests = Vec::new();
    let mut notes = Vec::new();
    let mut channel = VoiceChannel {
        tick: 7,
        generation: 0,
        voice_timing: true,
        dual_voice_wait: false,
        voice_slot_release: 12,
        state: &mut state,
        assets: &mut assets,
        requests: &mut requests,
        notes: &mut notes,
    };
    channel.stop_voice();
    assert!(channel.notes.is_empty());
    assert_eq!(channel.requests[0].kind, stop_type_se(2, 6));

    channel.state.voice = VoiceChannelState {
        alias: Some(1001),
        ticks: 10,
        ..VoiceChannelState::default()
    };
    channel.play_voice(2);
    assert!(matches!(
        channel.requests[1].kind,
        AudioRequestKind::Voice {
            alias: 1002,
            key: 0x2000_0001,
            params: SeParams {
                p5: 0,
                p6: 0x70,
                p7: 0x40,
                p8: 0
            },
            ..
        }
    ));

    channel.state.voice = VoiceChannelState {
        alias: Some(1002),
        ticks: 10,
        ..VoiceChannelState::default()
    };
    channel.stop_voice();
    assert_eq!(channel.requests[2].kind, stop_type_se(2, 6));
    assert_eq!(channel.state.voice.alias, None);
    assert_eq!(channel.state.voice_secondary.alias, None);
    // Expired logical timing still publishes a physical stop: IOP tails do
    // not depend on this timing helper's active alias.
    channel.state.voice = VoiceChannelState {
        alias: Some(1002),
        ticks: 1,
        elapsed: 10,
        ..VoiceChannelState::default()
    };
    channel.stop_voice();
    assert_eq!(channel.requests[3].kind, stop_type_se(2, 6));
    assert_eq!(
        channel
            .requests
            .iter()
            .map(|request| request.order)
            .collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
}

#[test]
fn lip_sync_uses_the_voice_keys_with_the_native_lookahead_and_bias() -> io::Result<()> {
    let lip = VoiceLipEnvelope::new(Arc::from([0u16, 12, 20, 30]), Arc::from([0u8, 7, 0, 3]))?;
    assert_eq!(lip.value_at(0.0, 6.0), 0, "t=9 selects values[0]");
    assert_eq!(lip.value_at(4.0, 6.0), 7, "t=13 selects values[1]");
    assert_eq!(lip.value_at(12.0, 6.0), 0, "t=21 selects values[2]");
    assert_eq!(lip.value_at(22.0, 6.0), 0, "past the final key is closed");
    Ok(())
}

#[test]
fn lip_sync_requires_two_keys() -> io::Result<()> {
    let lip = VoiceLipEnvelope::new(Arc::from([10u16]), Arc::from([7u8]))?;
    assert_eq!(lip.value_at(0.0, 6.0), 0);
    Ok(())
}

#[test]
fn dialogue_stop_reaches_the_native_voice_row() {
    use crate::native_sound::{NativeSoundProfile, RoomParameters};
    let mut owner = crate::bgm_control::BgmController::new(
        crate::bgm_control::QualifiedBgmInit::usa_small_ring(false),
    )
    .unwrap();
    owner
        .install_sound(NativeSoundProfile {
            libsd_sha256: [0; 32],
            driver_sha256: [[0; 32]; 3],
            room_table_sha256: [0; 32],
            rooms: [RoomParameters {
                mode: 5,
                depth: 0x1fff,
                delay: 0,
                feedback: 0,
                distance_curve: [1, 126, 5000, -31072],
            }; 8],
        })
        .unwrap();
    let mut state = AudioState {
        voice_base_word: Some(1),
        native_bgm: Some(owner),
        ..AudioState::default()
    };
    let mut assets = NoAssets;
    let mut requests = Vec::new();
    let mut notes = Vec::new();
    let mut channel = VoiceChannel {
        tick: 7,
        generation: 0,
        voice_timing: true,
        dual_voice_wait: false,
        voice_slot_release: 12,
        state: &mut state,
        assets: &mut assets,
        requests: &mut requests,
        notes: &mut notes,
    };
    channel.play_voice(3);
    channel.stop_voice();
    assert!(state.native_sound_error.is_none());
    let snapshot = state.native_bgm.as_ref().unwrap().snapshot();
    let rows = &snapshot.sound.as_ref().unwrap().rows;
    let voice = rows
        .iter()
        .flatten()
        .find(|row| row.packed & 0x7000_0000 == 0x2000_0000)
        .expect("the page voice owns a native row");
    assert!(voice.stop_pending, "StopTypeSe(2, 6) cut the page voice");
}
