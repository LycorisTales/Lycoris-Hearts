use super::*;

fn request() -> TalkRmfRequest {
    TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        explicit_character: false,
        speaker_default: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        packet: 1,
        raise_obi: false,
        argument5: false,
    }
}

/// A packet with `speakers` table entries and one one-glyph sentence.
fn packet(speakers: u32) -> Arc<[u8]> {
    let mut raw: Vec<u8> = [1u32, speakers]
        .into_iter()
        .chain((0..speakers).map(|index| 0x14 + index))
        .flat_map(u32::to_le_bytes)
        .collect();
    raw.extend([0x0f, 0x25, 0, 0, 1, 0, 0x30, 0, 0, 0]);
    Arc::from(raw)
}

fn speakers_initialised(state: &TalkState) -> usize {
    state
        .events
        .iter()
        .filter(|event| matches!(event, MessageEvent::RmfSpeakerInitialised { .. }))
        .count()
}

/// USA Command89 hands RmfStart the script's own SCR_DATA+0x10/+0x12
/// (`0x002D997C`, `0x002D9984`); an explicit word0 character only selects
/// the attachment. Character-0 speakers take that default (`0x002EC330`).
#[test]
fn character_zero_speakers_take_the_script_default() -> io::Result<()> {
    let mut raw: Vec<u8> = [1u32, 1, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    raw.extend([0x0f, 0x25, 0, 0, 1, 0, 0x30, 0, 0, 0]);
    let mut explicit = request();
    explicit.explicit_character = true;
    explicit.character = SpeakerEntry {
        character: 7,
        variant: 0,
    };
    let mut state = TalkState::default();
    state.start_asset(&explicit, MessageAsset::packet_only(Arc::from(raw)), 1, 1)?;
    assert_eq!(state.speakers, [explicit.speaker_default]);
    assert_eq!(state.runtime.config.default_character.character, 1);
    Ok(())
}

/// `RmfStart` refuses a speaker byte of 11 or more before its speaker loop
/// (`0x002EC304`); ten still open.
#[test]
fn eleven_speakers_are_refused_before_any_speaker() -> io::Result<()> {
    let mut refused = TalkState::default();
    let opened = refused.start_asset(&request(), MessageAsset::packet_only(packet(11)), 1, 1)?;
    assert!(!opened);
    assert!(!refused.runtime.window_open());
    assert_eq!(speakers_initialised(&refused), 0);

    let mut accepted = TalkState::default();
    let opened = accepted.start_asset(&request(), MessageAsset::packet_only(packet(10)), 1, 1)?;
    assert!(opened);
    assert_eq!(speakers_initialised(&accepted), 10);
    Ok(())
}

/// ReMiX `186#999/3~0/1` packet 1: the speaker byte is 4, so `RmfStart` reads
/// four speakers, but the stream lies tens of megabytes before the packet.
/// No window opens; nothing is refused as an error.
#[test]
fn a_stream_outside_the_packet_opens_no_window() -> io::Result<()> {
    let raw: Arc<[u8]> = Arc::from(
        &[
            0x07, 0x10, 0x00, 0x03, 0x04, 0x20, 0x8a, 0xff, 0xbe, 0x00, 0x0e, 0x4e, 0x03, 0x00,
            0x01, 0x00, 0x76, 0x00, 0x00, 0x00, 0x79, 0x00, 0x84, 0x00, 0x7d, 0x00, 0x90, 0x00,
        ][..],
    );
    let mut state = TalkState::default();
    let opened = state.start_asset(&request(), MessageAsset::packet_only(raw), 1, 1)?;
    assert!(!opened);
    assert!(!state.runtime.window_open());
    assert!(state.packet_bytes.is_none());
    assert_eq!(speakers_initialised(&state), 4);
    assert!(
        state
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code() == "message.packet.stream_outside")
    );
    Ok(())
}

/// CTalk::Process USA2EB310..2EB314 latches the new-press word and the
/// key-wait tests Cross on that copy (`_CbWaitTime` 2F2750), so a direction
/// or shoulder edge of the same Run does not take the press away.
#[test]
fn cross_with_a_direction_in_the_same_run_still_ends_the_key_wait() -> io::Result<()> {
    use crate::message::WindowInput;
    use crate::pad::{CROSS, L1, UP};
    assert!(session_trigger(Some(WindowInput::Up), CROSS | UP));
    assert!(session_trigger(Some(WindowInput::PreviousTab), CROSS | L1));
    assert!(
        session_trigger(Some(WindowInput::Confirm), 0),
        "the queued or policy press carries no pad word"
    );
    assert!(!session_trigger(Some(WindowInput::Up), UP));
    assert!(!session_trigger(None, 0));

    // One glyph, then a key-wait that never times out.
    let mut raw: Vec<u8> = [1u32, 1, 0x14]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    raw.extend([0x0f, 0x25, 0, 0, 1, 0]);
    raw.extend([0x07, 0x10, 0x00, 0x01]);
    raw.extend([0x30, 0]);
    raw.extend([0x0f, 0x20, 0xff, 0xff, 3, 0]);
    raw.extend([0, 0]);
    let mut state = TalkState::default();
    assert!(state.start_asset(&request(), MessageAsset::packet_only(Arc::from(raw)), 1, 1)?);
    for tick in 2..12 {
        state.step_with(1.0, tick, false, false, &mut NoVoiceSink)?;
    }
    assert!(state.runtime.waits_forever(), "the key-wait is up");
    // The Run's words are Cross and Up; the session's one input is Up.
    let trigger = session_trigger(Some(WindowInput::Up), CROSS | UP);
    state.step_with(1.0, 12, false, trigger, &mut NoVoiceSink)?;
    assert!(!state.runtime.waits_forever(), "Cross ended the wait");
    Ok(())
}
