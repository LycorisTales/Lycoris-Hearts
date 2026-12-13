use super::*;
use crate::message::talk::VoiceSink;

struct NoAssets;
impl super::super::EventAssets for NoAssets {}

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
        voice_load: 0,
        state: &mut state,
        assets: &mut assets,
        requests: &mut requests,
        notes: &mut notes,
        speaker_pans: &[],
    };
    channel.stop_voice();
    assert!(channel.notes.is_empty());
    assert_eq!(channel.requests[0].kind, stop_type_se(2, 6));

    channel.state.voice = VoiceChannelState {
        alias: Some(1001),
        ticks: 10,
        ..VoiceChannelState::default()
    };
    channel.play_voice(2, None);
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
fn lip_sync_uses_the_voice_keys_with_a_lookahead_and_bias() -> io::Result<()> {
    let lip = VoiceLipEnvelope::new(Arc::from([0u16, 12, 20, 30]), Arc::from([0u8, 7, 0, 3]))?;
    assert_eq!(lip.value_at(0.0, 6.0), 0, "t=9 selects values[0]");
    assert_eq!(lip.value_at(4.0, 6.0), 7, "t=13 selects values[1]");
    assert_eq!(lip.value_at(12.0, 6.0), 0, "t=21 selects values[2]");
    assert_eq!(lip.value_at(22.0, 6.0), 0, "past the final key is closed");
    Ok(())
}

struct OneSecondVoice;
impl super::super::EventAssets for OneSecondVoice {
    fn voice_length(&mut self, _alias: u32) -> io::Result<Option<VoiceLength>> {
        Ok(Some(VoiceLength {
            samples: 48_000,
            sample_rate: 48_000,
        }))
    }
}

#[test]
fn a_page_voice_is_read_before_it_plays_and_its_slot_frees_on_time() {
    use crate::message::talk::slot;
    let mut state = AudioState::default();
    state.voice_base_word = Some(1);
    let mut assets = OneSecondVoice;
    let mut requests = Vec::new();
    let mut notes = Vec::new();
    let mut channel = VoiceChannel {
        tick: 100,
        generation: 0,
        voice_timing: true,
        dual_voice_wait: false,
        voice_slot_release: 0,
        voice_load: 12,
        state: &mut state,
        assets: &mut assets,
        requests: &mut requests,
        notes: &mut notes,
        speaker_pans: &[],
    };
    assert!(channel.play_voice(3, None));
    // Nothing sounds yet: the talk sees the read and waits.
    assert!(channel.requests.is_empty());
    assert_eq!(channel.is_playing_se(), slot::LOADING);
    let mut published = None;
    for run in 1..=12 {
        let due = state.advance_voice();
        assert!(!state.voice.audible() || run == 12);
        if let Some(request) = due {
            published = Some((run, request));
        }
    }
    let (run, request) = published.expect("the voice plays when its read ends");
    assert_eq!(run, 12);
    assert!(matches!(
        request,
        AudioRequestKind::Voice { alias: 1003, .. }
    ));
    assert!(state.voice.audible());
    assert_eq!(state.voice.body_position(), 0);
    assert_eq!(state.voice.is_playing_se(), slot::ALLOCATED);
    // The slot holds for the read plus the 60-Run body, as long as before.
    for _ in 0..59 {
        assert!(state.advance_voice().is_none());
    }
    assert!(state.voice.playing());
    assert!(state.advance_voice().is_none());
    assert!(!state.voice.playing());
    assert_eq!(state.voice.is_playing_se(), slot::FREE);
}

#[test]
fn a_voice_stopped_while_it_is_read_never_plays() {
    let mut state = AudioState::default();
    state.voice_base_word = Some(1);
    let mut assets = OneSecondVoice;
    let mut requests = Vec::new();
    let mut notes = Vec::new();
    let mut channel = VoiceChannel {
        tick: 5,
        generation: 0,
        voice_timing: true,
        dual_voice_wait: false,
        voice_slot_release: 0,
        voice_load: 12,
        state: &mut state,
        assets: &mut assets,
        requests: &mut requests,
        notes: &mut notes,
        speaker_pans: &[],
    };
    assert!(channel.play_voice(1, None));
    state.advance_voice();
    let mut channel = VoiceChannel {
        tick: 6,
        generation: 0,
        voice_timing: true,
        dual_voice_wait: false,
        voice_slot_release: 0,
        voice_load: 12,
        state: &mut state,
        assets: &mut assets,
        requests: &mut requests,
        notes: &mut notes,
        speaker_pans: &[],
    };
    channel.stop_voice();
    for _ in 0..20 {
        assert!(state.advance_voice().is_none());
    }
}

#[test]
fn lip_keys_follow_scene_frames_without_stretching_the_audio_body() -> io::Result<()> {
    let mut state = AudioState::default();
    state.voice = VoiceChannelState {
        alias: Some(1),
        ticks: 60,
        load_ticks: 2,
        ..Default::default()
    };
    for _ in 0..2 {
        state.advance_voice_with_sync(0.5);
    }
    assert_eq!(state.voice.lip_position(), 0.);
    for _ in 0..20 {
        state.advance_voice_with_sync(0.5);
    }
    assert_eq!(state.voice.lip_position(), 10.);
    assert_eq!(state.voice.body_position(), 20);
    let lip = VoiceLipEnvelope::new(vec![0, 19, 30].into(), vec![1, 0, 0].into())?;
    assert_eq!(lip.value_at(state.voice.lip_position(), 6.), 1);
    for _ in 0..40 {
        state.advance_voice_with_sync(0.5);
    }
    assert!(!state.voice.playing());
    Ok(())
}
