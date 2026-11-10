//! A bust-up Create callback (`_CbBupVisible` 2F2EE0 -> CreateBustup 2EB5A0
//! -> CTalkBustup::Init, whose CreateCloneCharacter 2F03F0 draws the clone's
//! flares) runs inside PutText's record walk (`jalr` 2B8EB0 / 2B92F8). The
//! walk stops right after it so the world makes the clone, from the shared
//! stream, before the next callback (a balloon draw) takes its turn.
use super::*;
use crate::message::FixedPitch;

/// Speaker 7, the sentence record, `_CbBupVisible` mode 2 for speaker 1, one
/// glyph and the end record.
fn create_packet() -> Vec<u8> {
    let mut raw = vec![1, 0, 0, 0, 1, 0, 0, 0, 7, 0, 0, 0];
    raw.extend_from_slice(&[0x0f, 0x25, 0, 0, 1, 0]);
    raw.extend_from_slice(&[0x0e, 0x21, 1, 0, 2, 0]);
    raw.extend_from_slice(&[0x60, 0]);
    raw.extend_from_slice(&[0, 0]);
    raw
}

/// The Create record's token index: the one at byte 18 of the packet.
fn create_token(packet: &MessagePacket<'_>) -> usize {
    packet
        .tokens
        .iter()
        .position(|token| token.raw.starts_with(&[0x0e, 0x21]))
        .expect("the Create record is a token")
}

#[test]
fn a_bustup_create_stops_put_text_until_the_world_has_routed_it() -> io::Result<()> {
    let raw = create_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let mut talk = TalkRuntime::default();
    assert!(talk.start(&packet));
    talk.set_clone_yield(true);
    let mut runs = 0;
    while !talk.clone_yielded() {
        runs += 1;
        assert!(runs < 16, "the Create record was never reached");
        talk.step(&packet, &FixedPitch, PadInput::none())?;
    }
    let create = talk
        .events()
        .iter()
        .rposition(|event| matches!(event, MessageEvent::BustupVisibility { .. }))
        .expect("the Create callback ran");
    assert_eq!(
        create,
        talk.events().len() - 1,
        "nothing after the Create ran in this PutText call"
    );
    let stopped_at = talk.cursor_token_index();
    assert_eq!(
        stopped_at,
        create_token(&packet) + 1,
        "the walk stopped right after the Create record"
    );
    talk.continue_put_text(&packet, &FixedPitch, &mut NoVoiceSink)?;
    assert!(!talk.clone_yielded());
    for _ in 0..16 {
        if talk.window_state() == WindowState::Ended {
            break;
        }
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        assert!(!talk.clone_yielded(), "only one Create in the stream");
    }
    assert_eq!(talk.window_state(), WindowState::Ended);

    // Without the world holding the stream, PutText never stops.
    let mut plain = TalkRuntime::default();
    assert!(plain.start(&packet));
    for _ in 0..16 {
        plain.step(&packet, &FixedPitch, PadInput::none())?;
        assert!(!plain.clone_yielded());
    }
    Ok(())
}
