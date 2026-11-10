use super::*;
use crate::message::{BalloonKind, FixedPitch};

/// One page with one glyph: `0F 25` sentence, the glyph, `00` end.
fn one_glyph_packet() -> Vec<u8> {
    let mut raw = Vec::new();
    raw.extend_from_slice(&1_u32.to_le_bytes());
    raw.extend_from_slice(&0_u32.to_le_bytes());
    for word in [0x250f_u16, 0, 1, 0x0060, 0] {
        raw.extend_from_slice(&word.to_le_bytes());
    }
    raw
}

fn run_to_the_end(talk: &mut TalkRuntime, packet: &MessagePacket<'_>) -> io::Result<()> {
    assert!(talk.start(packet));
    for _ in 0..64 {
        talk.step(packet, &FixedPitch, PadInput::none())?;
        if talk.window_state() == WindowState::Ended {
            return Ok(());
        }
    }
    panic!("the end record was never reached");
}

fn count(talk: &TalkRuntime, wanted: &MessageEvent) -> usize {
    talk.events()
        .iter()
        .filter(|event| *event == wanted)
        .count()
}

const LOWER: MessageEvent = MessageEvent::ObiWindow { message: 0x0C };

#[test]
fn the_end_record_lowers_the_obi_hides_the_plate_and_drops_the_page() -> io::Result<()> {
    let raw = one_glyph_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let mut talk = TalkRuntime::default();
    run_to_the_end(&mut talk, &packet)?;
    // _CbEnd 2F3148..2F31F0: window 0x19 first, then window 6.
    let events = talk.events();
    assert_eq!(
        events[events.len() - 2..],
        [LOWER, MessageEvent::MessageEnded]
    );
    // 2F3198..2F31DC: the text is released with the message.
    assert!(talk.page().is_none());
    assert!(talk.window_open());

    // +0x29 (RmfStart 2EC5A4) keeps window 0x19 out of it.
    let mut quiet = TalkRuntime::new(TalkConfig {
        suppress_obi: true,
        ..TalkConfig::default()
    });
    run_to_the_end(&mut quiet, &packet)?;
    assert_eq!(count(&quiet, &LOWER), 0);
    assert_eq!(count(&quiet, &MessageEvent::MessageEnded), 1);
    quiet.step(&packet, &FixedPitch, PadInput::none())?;
    assert_eq!(count(&quiet, &LOWER), 0);
    assert_eq!(quiet.events().last(), Some(&MessageEvent::WindowClosed));
    Ok(())
}

#[test]
fn an_ended_talk_leaves_once_the_obi_has_stopped_moving() -> io::Result<()> {
    let raw = one_glyph_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let mut talk = TalkRuntime::default();
    run_to_the_end(&mut talk, &packet)?;
    // CTalk::Process 2EB490..2EB4A8: -1 (no obi), 0 (down) and 1 (up) leave.
    for still in [None, Some(-1), Some(0), Some(1)] {
        let mut talk = talk.clone();
        if let Some(result) = still {
            talk.set_exit_obi_result(result);
        }
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        assert_eq!(talk.window_state(), WindowState::Closed, "{still:?}");
    }
    // 2 (lowering) and 3 (raising) keep the talk for the Run.
    for moving in [2, 3, 2] {
        talk.set_exit_obi_result(moving);
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        assert_eq!(talk.window_state(), WindowState::Ended, "{moving}");
        assert_eq!(count(&talk, &MessageEvent::WindowClosed), 0);
    }
    talk.set_exit_obi_result(0);
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    assert_eq!(talk.window_state(), WindowState::Closed);
    // RmfExit 2EBE60..2EBEB0: _CbEnd does nothing a second time, and window
    // 0x19 gets its three messages again.
    let events = talk.events();
    assert_eq!(
        events[events.len() - 2..],
        [LOWER, MessageEvent::WindowClosed]
    );
    assert_eq!(count(&talk, &LOWER), 2);
    assert_eq!(count(&talk, &MessageEvent::MessageEnded), 1);
    Ok(())
}

#[test]
fn a_forced_exit_runs_the_end_itself_after_releasing_the_choice() -> io::Result<()> {
    let raw = one_glyph_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    // Two options, as CreateBalloonMessage reads them past the record.
    let mut options = vec![0_u8; 8];
    for word in [0x0010_u16, 0x0011, 0x000a, 0x0012, 0, 0x0013, 0] {
        options.extend_from_slice(&word.to_le_bytes());
    }
    let mut talk = TalkRuntime::default();
    assert!(talk.start(&packet));
    talk.balloon
        .open(BalloonKind::Balloon, 0, 0, 0, 2, Vec::new(), &options, 8, 0);
    talk.pending_selection = Some((0, 0x24));
    assert!(talk.balloon.is_live());
    // _CbEnd 2F312C..2F3134: a live choice (+0x140) leaves the talk running.
    talk.end_message();
    assert_eq!(talk.window_state(), WindowState::Running);
    assert_eq!(count(&talk, &MessageEvent::MessageEnded), 0);

    // RmfExit 2EBE50..2EBEB0: ReleaseBalloonMessage, _CbEnd, window 0x19.
    talk.rmf_exit(&mut NoVoiceSink);
    assert!(!talk.balloon.is_live());
    assert!(talk.balloon_options().is_empty());
    assert_eq!(talk.pending_selection(), None);
    assert_eq!(talk.window_state(), WindowState::Closed);
    let events = talk.events();
    assert_eq!(
        events[events.len() - 4..],
        [
            LOWER,
            MessageEvent::MessageEnded,
            LOWER,
            MessageEvent::WindowClosed
        ]
    );
    Ok(())
}

#[test]
fn rmf_start_text_defaults_are_set_default_text_param() {
    // SetDefaultTextParam 2EB718..2EB7C4 and its 0x800 for TextOut (2EB730).
    let style = TalkConfig::default().initial_style;
    assert_eq!(style.colour, 0x80A0_A0A0);
    assert_eq!(style.shadow, 0);
    assert_eq!(style.speed, 0x0800);
    assert_eq!(style.font_page, 1);
    // 2EB72C, 2EB784..2EB78C: 0x1000 x 0x1000.
    assert_eq!(
        (style.dimensions.width, style.dimensions.height),
        (0x1000, 0x1000)
    );
}

/// _CbBupReleaseCount USA2F2A40 past its ten counts: byte 10 reaches the
/// camera-side bytes +0x1D0/+0x1D1, byte 15 the speaker mode +0x1DA, and
/// byte 18 the callback result +0x1E0 that the dispatcher (2F32A4) answers.
#[test]
fn release_count_past_the_table_reaches_later_ctalk_fields() {
    let mut talk = TalkRuntime::default();
    talk.set_camera_side(vec![0; 10]);
    assert_eq!(talk.release_count_overflow(11, 0xFF9C), 0);
    assert_eq!(&talk.camera_side_table()[..2], &[-100, -1]);
    assert_eq!(talk.release_count_overflow(16, 0x0203), 0);
    assert_eq!(talk.speaker_mode, 3);
    assert_eq!(talk.release_count_overflow(19, 0x0102), 0x0102);
    assert_eq!(talk.release_count_overflow(20, 0x0102), 0x0102_0000);
    assert_eq!(talk.release_count_overflow(1, 5), 0);
}
