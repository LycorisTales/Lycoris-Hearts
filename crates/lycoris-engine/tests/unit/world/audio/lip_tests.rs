use super::*;
use crate::message::talk::VoiceSink;

struct NoAssets;
impl super::super::EventAssets for NoAssets {}

#[test]
fn evd_stop_refuses_only_when_it_matches_a_live_voice() {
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
    assert_eq!(
        world
            .accuracy_fault
            .as_ref()
            .map(|fault| fault.finding.as_str()),
        Some("MA07")
    );
}

#[test]
fn only_active_dialogue_stop_and_replacement_report_missing_voice_fade() {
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
    assert!(
        channel.notes.is_empty(),
        "stopping no voice is a native no-op"
    );

    channel.state.voice = VoiceChannelState {
        alias: Some(1001),
        ticks: 10,
        ..VoiceChannelState::default()
    };
    channel.play_voice(2);
    assert!(channel.notes.iter().any(|note| matches!(
        note,
        AudioNote::VoiceReplacementHardCut {
            old_alias: 1001,
            new_alias: 1002
        }
    )));

    channel.state.voice = VoiceChannelState {
        alias: Some(1002),
        ticks: 10,
        ..VoiceChannelState::default()
    };
    channel.stop_voice();
    assert!(
        channel
            .notes
            .iter()
            .any(|note| matches!(note, AudioNote::VoiceStopUnpublished { alias: 1002 }))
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
