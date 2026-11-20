use lycoris_engine::message::{
    AttachMode, FixedPitch, MessageAsset, MessagePacket, PadInput, PageStyle, TalkConfig,
    TalkRuntime, WindowState,
    talk::{MessageEvent, VoiceSink, slot},
};
use lycoris_formats::rmf;
use std::io;

const TOKEN_LIMIT: usize = 1 << 16;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

// -------------------------------------------------------- fixture builders --

/// `packet+0x00` glyph count, the `+0x04` speaker table, then the stream.
fn packet_bytes(glyph_count: u32, speakers: &[(u16, u16)], stream: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&glyph_count.to_le_bytes());
    out.extend_from_slice(&(speakers.len() as u32).to_le_bytes());
    for (character, variant) in speakers {
        out.extend_from_slice(&character.to_le_bytes());
        out.extend_from_slice(&variant.to_le_bytes());
    }
    out.extend_from_slice(stream);
    out
}

fn sentence(flags: u16, glyphs: u16) -> Vec<u8> {
    let mut out = vec![0x0f, 0x25];
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&glyphs.to_le_bytes());
    out
}
fn speaker(selector: u16, mode: u16) -> Vec<u8> {
    let mut out = vec![0x0e, 0x20];
    out.extend_from_slice(&selector.to_le_bytes());
    out.extend_from_slice(&mode.to_le_bytes());
    out
}
fn speed(value: u16) -> Vec<u8> {
    let mut out = vec![0x07, 0x10];
    out.extend_from_slice(&value.to_le_bytes());
    out
}
fn position(x: i16, y: i16) -> Vec<u8> {
    let mut out = vec![0x04, 0x20];
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    out
}
fn dimensions(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0x03, 0x20];
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out
}
fn wait(duration: u16, flags: u16) -> Vec<u8> {
    let mut out = vec![0x0f, 0x20];
    out.extend_from_slice(&duration.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out
}

fn play_se(channel: u16, id: u16) -> Vec<u8> {
    let mut out = vec![0x0f, 0x28];
    out.extend_from_slice(&channel.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out
}
fn signal(value: u16) -> Vec<u8> {
    let mut out = vec![0x06, 0x10];
    out.extend_from_slice(&value.to_le_bytes());
    out
}
fn glyph(word: u16) -> Vec<u8> {
    word.to_le_bytes().to_vec()
}
const SPACE: [u8; 2] = [0x01, 0x00];
const NEWLINE: [u8; 2] = [0x0a, 0x00];
const END: [u8; 2] = [0x00, 0x00];

fn stream(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// A page shaped like `500/13` packet 0: speaker, speed 3, position, glyphs,
/// a 60-frame dwell and the end.
fn typing_packet() -> Vec<u8> {
    packet_bytes(
        5,
        &[(280, 0)],
        &stream(&[
            &sentence(0, 5),
            &speaker(1, 1),
            &speed(0x0300),
            &position(-40, 190),
            &glyph(0x0060),
            &glyph(0x0061),
            &glyph(0x0062),
            &SPACE,
            &glyph(0x0063),
            &glyph(0x0064),
            &wait(60, 3),
            &END,
        ]),
    )
}

fn run(packet: &MessagePacket<'_>, ticks: usize) -> io::Result<Vec<(usize, Option<usize>, bool)>> {
    let mut talk = TalkRuntime::new(TalkConfig::default());
    talk.start(packet);
    let mut out = Vec::new();
    for _ in 0..ticks {
        talk.step(packet, &FixedPitch, PadInput::none())?;
        out.push((talk.revealed(), talk.page_index(), talk.window_open()));
    }
    Ok(out)
}

// ------------------------------------------------------- reveal and timing --

#[test]
fn the_typewriter_reveals_three_then_one_every_three_frames() -> io::Result<()> {
    let raw = typing_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let frames = run(&packet, 12)?;
    let revealed: Vec<usize> = frames.iter().map(|frame| frame.0).collect();
    assert_eq!(revealed[0], 0, "tick 1 opens page 0 with nothing revealed");
    assert_eq!(frames[0].1, Some(0), "the page is open on tick 1");
    assert_eq!(revealed[1], 3, "tick 2 reveals three drawn tokens");
    assert_eq!(revealed[2], 3);
    assert_eq!(revealed[3], 3);
    assert_eq!(revealed[4], 4, "tick 5 reveals the fourth");
    assert_eq!(revealed[7], 5, "tick 8 reveals the fifth");
    Ok(())
}

#[test]
fn only_glyphs_and_spaces_spend_the_typewriter_budget() -> io::Result<()> {
    let free_records = stream(&[
        &NEWLINE,
        &position(-40, 190),
        &dimensions(0x0B33, 0x1666),
        &[0x02, 0x20, 0x6a, 0x69, 0x5f, 0x80],
    ]);
    let body = stream(&[
        &sentence(0, 2),
        &speed(0x0300),
        &glyph(0x0060),
        &glyph(0x0061),
        &glyph(0x0062),
        &free_records,
        &SPACE,
        &glyph(0x0063),
        &wait(60, 3),
        &END,
    ]);
    let raw = packet_bytes(4, &[(280, 0)], &body);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let frames = run(&packet, 10)?;
    let revealed: Vec<usize> = frames.iter().map(|frame| frame.0).collect();
    assert_eq!(
        revealed[1], 3,
        "the three glyphs come out together; the four free records after them \
         cost nothing and are walked in the same Run"
    );
    assert_eq!(revealed[2], 3);
    assert_eq!(revealed[3], 3);
    assert_eq!(
        revealed[4], 4,
        "the space is the fourth spending token, three Runs later"
    );
    assert_eq!(
        revealed[7], 5,
        "and the glyph after it three Runs after that"
    );
    Ok(())
}

#[test]
fn saved_message_speed_is_live_and_survives_restore() -> io::Result<()> {
    let raw = typing_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    talk.set_accuracy_boundary(true, 7);
    talk.set_observed_message_speed(0);
    assert!(talk.start(&packet));
    for _ in 0..4 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
    }
    assert_eq!(talk.revealed(), 3);
    // The saved bits are read at each glyph; a change during the page
    // affects the next callback and is retained in a checkpoint clone.
    talk.set_observed_message_speed(3);
    let mut restored = talk.clone();
    for _ in 0..4 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        restored.step(&packet, &FixedPitch, PadInput::none())?;
    }
    assert_eq!(talk.revealed(), restored.revealed());
    assert_eq!(talk.revealed(), 4, "the space still draws at speed 3");

    let voiced = voiced_packet();
    let packet = MessagePacket::parse(0, &voiced, PageStyle::default(), TOKEN_LIMIT)?;
    for (speed, accepted, drawn) in [
        (0, true, 1),
        (1, true, 1),
        (2, false, 1),
        (2, true, 0),
        (3, true, 0),
    ] {
        let mut talk = TalkRuntime::new(TalkConfig::default());
        talk.set_accuracy_boundary(true, 8);
        talk.set_observed_message_speed(speed);
        assert!(talk.start(&packet));
        let mut voice = ScriptedSlot::new(vec![]);
        voice.accepted = accepted;
        for _ in 0..8 {
            talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
        }
        assert_eq!(talk.revealed(), drawn, "speed {speed}, accepted {accepted}");
    }
    Ok(())
}

#[test]
fn voice_only_keeps_a_voiced_line_hidden_across_its_spaces() -> io::Result<()> {
    // Voices bits 2 consume each glyph without drawing once the voice plays.
    // The window draws a prefix of the page, so the spaces between words must
    // not count either, or each one would expose the hidden glyph before it.
    let raw = packet_bytes(
        1,
        &[(280, 0)],
        &stream(&[
            &sentence(0, 1),
            &speaker(1, 1),
            &speed(0x0100),
            &play_se(0x1F, 4),
            &glyph(0x0060),
            &SPACE,
            &glyph(0x0061),
            &SPACE,
            &glyph(0x0062),
            &wait(60, 3),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    for (speed, drawn) in [(0, 5), (2, 0)] {
        let mut talk = TalkRuntime::new(TalkConfig::default());
        talk.set_accuracy_boundary(true, 8);
        talk.set_observed_message_speed(speed);
        assert!(talk.start(&packet));
        let mut voice = ScriptedSlot::new(vec![]);
        voice.accepted = true;
        for _ in 0..16 {
            talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
        }
        assert_eq!(talk.revealed(), drawn, "speed {speed}");
    }
    Ok(())
}

#[test]
fn voice_only_moves_a_voiced_name_plate_or_keeps_the_old_one() -> io::Result<()> {
    // Voices 2 after the page's voice started sends the plate at y 0xB8 with
    // the side flag inverted, and only beside a bust-up; the name-window
    // callback refuses it otherwise and the earlier plate stays.
    let mut name = vec![0x0e, 0x4e];
    for half in [1u16, 1, 96, 0] {
        name.extend_from_slice(&half.to_le_bytes());
    }
    let raw = packet_bytes(
        1,
        &[(280, 0)],
        &stream(&[
            &sentence(0, 1),
            &speaker(1, 1),
            &play_se(0x1F, 4),
            &name,
            &glyph(0x0060),
            &wait(60, 3),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    for (speed, flipped, y) in [(0, false, 96), (2, true, 0xB8)] {
        let mut talk = TalkRuntime::new(TalkConfig::default());
        talk.set_accuracy_boundary(true, 8);
        talk.set_observed_message_speed(speed);
        assert!(talk.start(&packet));
        let mut voice = ScriptedSlot::new(vec![]);
        voice.accepted = true;
        for _ in 0..4 {
            talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
        }
        let window = talk.snapshot(0).name_window.expect("plate");
        assert_eq!((window.flipped, window.y), (flipped, y), "speed {speed}");
        if flipped {
            assert_eq!(talk.refuse_flipped_name_window(), None);
            assert_eq!(talk.snapshot(0).name_window, None);
        }
    }
    Ok(())
}

#[test]
fn text_only_settings_skip_all_rmf_sound_callbacks_and_keep_authored_text_wait() -> io::Result<()> {
    #[derive(Default)]
    struct SoundProbe {
        voices: usize,
        effects: usize,
        asked: usize,
    }
    impl VoiceSink for SoundProbe {
        fn play_voice(&mut self, _: u16, _: Option<usize>) -> bool {
            self.voices += 1;
            true
        }
        fn play_sound(&mut self, _: i32, _: u16) {
            self.effects += 1;
        }
        fn is_playing_se(&mut self) -> u32 {
            self.asked += 1;
            slot::ALLOCATED
        }
    }
    let raw = packet_bytes(
        1,
        &[],
        &stream(&[
            &sentence(0, 1),
            &speed(0x0100),
            &play_se(0x1f, 4),
            &play_se(0, 7),
            &glyph(0x0060),
            &wait(5, 3),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    for mode in lycoris_engine::game_state::DialogueMode::ALL {
        let mut talk = TalkRuntime::new(TalkConfig {
            message_speed: mode.native_bits(),
            ..TalkConfig::default()
        });
        let mut sound = SoundProbe::default();
        assert!(talk.start(&packet));
        for _ in 0..24 {
            talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut sound)?;
        }
        if mode == lycoris_engine::game_state::DialogueMode::TextOnly {
            assert_eq!((sound.voices, sound.effects, sound.asked), (0, 0, 0));
            assert_eq!(talk.voice_state(), 0);
            assert!(
                !talk.window_open(),
                "Text Only completes the authored five-frame dwell"
            );
        } else {
            assert_eq!((sound.voices, sound.effects), (1, 1));
            assert!(sound.asked > 0);
            assert!(
                talk.window_open(),
                "the sounding voice still owns its native wait"
            );
            let expected =
                usize::from(mode == lycoris_engine::game_state::DialogueMode::VoiceAndText);
            assert_eq!(talk.revealed(), expected);
        }
    }
    Ok(())
}

#[test]
fn the_dwell_ends_on_its_own_or_on_a_confirm_press() -> io::Result<()> {
    let raw = packet_bytes(
        1,
        &[(1, 0)],
        &stream(&[
            &sentence(0, 1),
            &speed(0x0100),
            &glyph(0x0060),
            &wait(60, 3),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    for _ in 0..3 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
    }
    assert!(talk.waiting(), "the dwell is running");
    let snapshot = talk.snapshot(3);
    assert_eq!(snapshot.wait_flags, 3 & 0xFD, "+0x11C = flags & 0xFD");
    assert_eq!(snapshot.cursor, Some(1.0), "SetCursorMode(2, ...) is live");
    // Long before the 60 frames are up, a press finishes it, the End record
    // runs in the same frame, and the window survives one more frame.
    talk.step(&packet, &FixedPitch, PadInput::press())?;
    assert_eq!(talk.window_state(), WindowState::Ended);
    assert!(talk.window_open(), "the window is open for one more frame");
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    assert_eq!(talk.window_state(), WindowState::Closed);

    // With no input it ends on its own at 60 frames.
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    let mut ticks = 0;
    while talk.window_open() && ticks < 400 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        ticks += 1;
    }
    // Tick 1 is the page break, tick 2 the reveal plus the dwell's first
    // decrement to 59, ticks 3-61 the remaining 59, and the End record runs on
    // tick 61 with the close on tick 62.
    assert_eq!(ticks, 62);
    Ok(())
}

#[test]
fn a_selection_record_runs_its_state_machine() -> io::Result<()> {
    let mut choice = vec![0x0f, 0x24];
    choice.extend_from_slice(&[0, 0, 0, 0]);
    let raw = packet_bytes(
        1,
        &[(1, 0)],
        &stream(&[
            &sentence(0, 1),
            &speed(0x0100),
            &glyph(0x0060),
            &choice,
            &wait(3, 0),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    assert!(packet.pages[0].records.selection);
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    for _ in 0..6 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
    }
    let pending = talk
        .pending_selection()
        .ok_or_else(|| invalid("the stream did not stop on the selection record"))?;
    assert_eq!(pending.1, 0x24);
    let live = talk
        .balloon
        .live()
        .ok_or_else(|| invalid("the choice did not open"))?
        .clone();
    assert_eq!(live.count(), 0);
    assert!(
        live.waits_forever(),
        "a zero timeout word is 0xFFFF is FLT_MAX"
    );
    assert_eq!(
        live.frame_refused,
        Some(0),
        "CreateBalloon refuses a count outside 2..=4"
    );
    assert!(talk.window_open(), "the window stays open while it waits");

    let remaining = live.open_clock;
    assert!(remaining > 0.0, "the open animation is running");
    let mut runs = 0u32;
    while talk.balloon.is_live() {
        talk.set_balloon_input(Some(lycoris_engine::message::WindowInput::Confirm), None);
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        runs += 1;
        assert!(runs < 64, "cross never closed the choice");
    }
    assert_eq!(
        runs,
        remaining as u32 + 1,
        "every frame of the choice wait is paid before the edge word is read"
    );
    assert_eq!(
        talk.selection_result(),
        1,
        "the selection result is cursor + 1, which condition 05 reads"
    );
    assert!(
        talk.events()
            .iter()
            .any(|event| matches!(event, MessageEvent::SelectionAnswered { choice: 1, .. }))
    );
    for _ in 0..6 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
    }
    assert!(!talk.window_open());
    Ok(())
}

#[test]
fn voice_only_keeps_voiced_choice_options_visible_and_selectable() -> io::Result<()> {
    let choice = [0x0f, 0x24, 0, 0, 2, 0];
    let raw = packet_bytes(
        2,
        &[],
        &stream(&[
            &sentence(0, 2),
            &speed(0),
            &play_se(0x1f, 4),
            &choice,
            &stream(&[&glyph(0x0060), &END]),
            &stream(&[&glyph(0x0061), &END]),
            &wait(1, 0),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig {
        message_speed: 2,
        ..Default::default()
    });
    let mut voice = ScriptedSlot::new(vec![slot::ALLOCATED; 64]);
    assert!(talk.start(&packet));
    for _ in 0..4 {
        talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
    }
    assert_eq!(talk.voice_state(), 1);
    assert_eq!(talk.balloon_options().len(), 2);
    assert!(talk.balloon_options().iter().all(|page| {
        page.lines
            .iter()
            .map(|line| line.glyphs.len())
            .sum::<usize>()
            == 1
    }));
    for _ in 0..50 {
        talk.set_balloon_input(Some(lycoris_engine::message::WindowInput::Confirm), None);
        talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
        if !talk.balloon.is_live() {
            break;
        }
    }
    assert!(!talk.balloon.is_live());
    assert_eq!(talk.selection_result(), 1);
    Ok(())
}

#[test]
fn trigger_type_four_releases_when_the_signal_reaches_its_flags() -> io::Result<()> {
    let raw = packet_bytes(
        2,
        &[(1, 0)],
        &stream(&[
            &sentence(0, 2),
            &speed(0x0100),
            &glyph(0x0060),
            &signal(1),
            &glyph(0x0061),
            &signal(3),
            &wait(1, 0),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    assert_eq!(packet.pages[0].records.signals, vec![1, 3]);
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    let mut seen = Vec::new();
    for tick in 1..=8u64 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        let snapshot = talk.snapshot(tick);
        seen.push((snapshot.signal, snapshot.blocking(0), snapshot.blocking(3)));
    }
    assert_eq!(seen[0].0, 0, "no signal before the first reveal");
    assert!(seen[0].1 && seen[0].2, "a fresh window blocks either way");
    let released = seen
        .iter()
        .position(|entry| !entry.2)
        .ok_or_else(|| invalid("the flags-3 trigger never released"))?;
    assert_eq!(seen[released].0, 3);
    assert!(
        seen[released].1,
        "the flags-0 trigger still waits for the whole line"
    );
    Ok(())
}

// ------------------------------------------------------------------ layout --

#[test]
fn a_ruby_run_becomes_its_own_line_and_the_outer_line_resumes() -> io::Result<()> {
    let ruby_start = vec![0x09, 0x10, 0xBC, 0x00];
    let ruby_end = vec![0x09, 0x11, 0xBC, 0x00];
    let raw = packet_bytes(
        4,
        &[(1, 0)],
        &stream(&[
            &sentence(0, 4),
            &dimensions(0x0E66, 0x1000),
            &position(0, 190),
            &glyph(0x0060),
            &ruby_start,
            &dimensions(0x0A14, 0x0B33),
            &position(4, 160),
            &glyph(0x0061),
            &glyph(0x0062),
            &ruby_end,
            &glyph(0x0063),
            &wait(60, 3),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let page = packet
        .layout(0, [0, 0], &FixedPitch)
        .ok_or_else(|| invalid("page 0 did not lay out"))?;
    let ruby: Vec<&_> = page.lines.iter().filter(|line| line.ruby).collect();
    assert_eq!(ruby.len(), 1, "one ruby run");
    assert_eq!(ruby[0].glyph_count, 2);
    assert_eq!(ruby[0].dimensions.width, 0x0A14);
    assert_eq!(ruby[0].width, 2 * 20, "(0x0A14 << 5) >> 12 = 20");
    let body: Vec<&_> = page.lines.iter().filter(|line| !line.ruby).collect();
    assert_eq!(body.len(), 1);
    assert_eq!(body[0].glyph_count, 2, "the outer line keeps both glyphs");
    assert_eq!(
        body[0].width,
        2 * 28,
        "the outer run keeps its own dimensions"
    );
    Ok(())
}

// ------------------------------------------------ the voiced page's dwell --

struct ScriptedSlot {
    answers: Vec<u32>,
    asked: usize,
    accepted: bool,
}

impl ScriptedSlot {
    fn new(answers: Vec<u32>) -> Self {
        Self {
            answers,
            asked: 0,
            accepted: true,
        }
    }
}

impl VoiceSink for ScriptedSlot {
    fn play_voice(&mut self, _page_voice: u16, _: Option<usize>) -> bool {
        self.accepted
    }
    fn is_playing_se(&mut self) -> u32 {
        let answer = self.answers.get(self.asked).copied().unwrap_or(slot::FREE);
        self.asked += 1;
        answer
    }
}

/// A page shaped like `500/13`'s: one glyph, a voice on channel `0x1F`, and a
/// `0F 20` dwell of 60 with flags 3.
fn voiced_packet() -> Vec<u8> {
    packet_bytes(
        1,
        &[(280, 0)],
        &stream(&[
            &sentence(0, 1),
            &speaker(1, 1),
            &speed(0x0100),
            &play_se(0x1F, 4),
            &glyph(0x0060),
            &wait(60, 3),
            &END,
        ]),
    )
}

/// A two-lane sink for the dual-language recording mode: the first lane's
/// answers, and a second lane that stays `ALLOCATED` for `second` Runs.
struct DualSlot {
    first: Vec<u32>,
    asked: usize,
    /// Runs the second lane still holds. `None` is no second lane at all,
    /// which is what every ordinary sink answers and what makes the predicate
    /// the single-lane one.
    second: Option<u32>,
}

impl VoiceSink for DualSlot {
    fn play_voice(&mut self, _page_voice: u16, _: Option<usize>) -> bool {
        true
    }
    fn is_playing_se(&mut self) -> u32 {
        let answer = self.first.get(self.asked).copied().unwrap_or(slot::FREE);
        self.asked += 1;
        answer
    }
    fn is_playing_se_secondary(&mut self) -> Option<u32> {
        let remaining = self.second.as_mut()?;
        if *remaining == 0 {
            return Some(slot::FREE);
        }
        *remaining -= 1;
        Some(slot::ALLOCATED)
    }
}

fn run_dual(first: Vec<u32>, second: Option<u32>) -> io::Result<usize> {
    let raw = voiced_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    let mut voice = DualSlot {
        first,
        asked: 0,
        second,
    };
    assert!(talk.start(&packet));
    let mut ticks = 0usize;
    while talk.window_open() && ticks < 4000 {
        talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
        ticks += 1;
    }
    Ok(ticks)
}

#[test]
fn a_voiced_page_with_a_second_lane_holds_for_the_longer_clip() -> io::Result<()> {
    // The first lane sounds for twenty Runs and is then released.
    let first: Vec<u32> = std::iter::repeat_n(slot::ALLOCATED, 20).collect();
    let single = run_dual(first.clone(), None)?;
    // A second lane shorter than the first changes nothing: the first is
    // already the longer clip.
    assert_eq!(
        run_dual(first.clone(), Some(5))?,
        single,
        "a shorter second lane never shortens or lengthens the page"
    );
    // A second lane that outlives the first holds the page for the extra Runs.
    let longer = run_dual(first.clone(), Some(60))?;
    assert!(
        longer > single,
        "the page must hold past the first lane's end: {longer} vs {single}"
    );
    // And a second lane with nothing in it (a line voiced in one language
    // only) is the single-lane page again.
    assert_eq!(
        run_dual(first, Some(0))?,
        single,
        "a lane with no clip must not hold the page"
    );
    Ok(())
}

#[test]
fn auto_advance_presses_only_a_never_ending_dwell() -> io::Result<()> {
    fn run(duration: u16, auto: bool) -> io::Result<usize> {
        let raw = packet_bytes(
            1,
            &[(1, 0)],
            &stream(&[
                &sentence(0, 1),
                &speed(0x0100),
                &glyph(0x0060),
                &wait(duration, 3),
                &END,
            ]),
        );
        let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
        let mut talk = TalkRuntime::new(TalkConfig::default());
        assert!(talk.start(&packet));
        let mut ticks = 0usize;
        while talk.window_open() && ticks < 400 {
            // The session's own gate: `world::TalkState::step_with` presses
            // only while `waits_forever` is true.
            let pad = if auto && talk.waits_forever() {
                PadInput::press()
            } else {
                PadInput::none()
            };
            talk.step(&packet, &FixedPitch, pad)?;
            ticks += 1;
        }
        Ok(ticks)
    }
    assert_eq!(run(60, false)?, 62, "the authored 60-frame dwell");
    assert_eq!(
        run(60, true)?,
        62,
        "auto-advance must not collapse an authored dwell"
    );

    assert_eq!(run(0xFFFF, true)?, 4);
    assert_eq!(run(0xFFFF, false)?, 400, "with no press it never ends");
    Ok(())
}

fn talk_request(packet: u16) -> lycoris_engine::message::TalkRmfRequest {
    lycoris_engine::message::TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: lycoris_engine::message::SpeakerEntry {
            character: 0,
            variant: 0,
        },
        explicit_character: false,
        speaker_default: lycoris_engine::message::SpeakerEntry {
            character: 0,
            variant: 0,
        },
        packet,
        raise_obi: false,
        argument5: false,
    }
}

/// Starting a message refuses a live talk before changing its packet/speakers.
/// The old portrait's release count must reach its own WindowClosed callback.
#[test]
fn overlapping_rmf_start_preserves_the_original_dialogue_until_exit() -> io::Result<()> {
    use lycoris_engine::world::talk::TalkState;
    use std::sync::Arc;
    let original: Arc<[u8]> = packet_bytes(
        1,
        &[(264, 100)],
        &stream(&[
            &sentence(0, 1),
            &speaker(1, 1),
            &glyph(0x60),
            &wait(2, 0),
            &END,
        ]),
    )
    .into();
    let replacement: Arc<[u8]> = packet_bytes(
        1,
        &[(1, 0)],
        &stream(&[&sentence(0, 1), &speaker(1, 1), &glyph(0x61), &END]),
    )
    .into();
    let mut state = TalkState::default();
    assert!(state.start(&talk_request(7), Arc::clone(&original), 0, 1)?);
    state.runtime.seed_release_counts(&|_| false);
    let events = state.events.clone();
    let speakers = state.speakers.clone();
    let portraits = state.runtime.snapshot(0).portraits;
    let mut request = talk_request(99);
    request.attach_mode = AttachMode::MapMessages;
    request.raise_obi = !state.runtime.config.raise_obi;
    assert!(!state.start(&request, Arc::clone(&replacement), 1, 1)?);
    assert_eq!(state.packet_index, 7);
    assert_eq!(state.speakers, speakers);
    assert_eq!(state.events, events);
    assert_eq!(state.runtime.snapshot(0).portraits, portraits);
    assert!(
        state
            .packet_bytes
            .as_ref()
            .is_some_and(|bytes| Arc::ptr_eq(bytes, &original))
    );
    let packet = MessagePacket::parse(99, &replacement, PageStyle::default(), TOKEN_LIMIT)?;
    assert!(!state.runtime.start(&packet));
    assert_eq!(state.runtime.snapshot(0).portraits, portraits);
    let mut closed = false;
    for tick in 1..=100 {
        state.step(1.0, tick, false)?;
        if state
            .events
            .iter()
            .any(|event| matches!(event, MessageEvent::WindowClosed))
        {
            closed = true;
            assert_eq!(state.snapshot.portraits, portraits);
            break;
        }
    }
    assert!(closed, "the original dialogue must own its normal RmfExit");
    assert!(state.start(&request, replacement, 101, 1)?);
    assert_eq!(state.packet_index, 99);
    Ok(())
}

#[test]
fn jump_decodes_condition_and_resumes_at_an_rmf_target_in_the_same_run() -> io::Result<()> {
    use lycoris_engine::message::talk::NoVoiceSink;
    use lycoris_engine::world::talk::TalkState;
    use std::sync::Arc;

    let speakers = &[(7u16, 2u16)];
    let destination_stream = stream(&[&sentence(0, 1), &speed(0), &glyph(0x60), &END]);
    let destination = packet_bytes(1, speakers, &destination_stream);
    let first_offset = 0x20u32;
    let mut jump = vec![0x0f, 0x67, 3, 0];
    jump.extend_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
    // 0x0c..0x0f are filled once packet 0's size is known.
    jump.extend_from_slice(&[0; 4]);
    let first_stream = stream(&[&sentence(0, 0), &speed(0), &jump, &END]);
    let first = packet_bytes(0, speakers, &first_stream);
    let second_offset = first_offset + first.len() as u32;
    let target = second_offset + 12; // packet 1's first stream record
    jump[12..16].copy_from_slice(&target.to_le_bytes());
    let first = packet_bytes(
        0,
        speakers,
        &stream(&[&sentence(0, 0), &speed(0), &jump, &END]),
    );
    let mut rmf = vec![0u8; first_offset as usize];
    rmf[..4].copy_from_slice(b"RMF1");
    rmf[0x10..0x14].copy_from_slice(&2u32.to_le_bytes());
    rmf[0x18..0x1c].copy_from_slice(&first_offset.to_le_bytes());
    rmf[0x1c..0x20].copy_from_slice(&second_offset.to_le_bytes());
    rmf.extend_from_slice(&first);
    rmf.extend_from_slice(&destination);
    let asset = MessageAsset {
        resource_bytes: Some(Arc::from(rmf)),
        packet: Arc::from(first),
        simple_packets: Arc::default(),
        local_tiles: None,
        table_base: Some(rmf::TableBase::English),
    };
    let mut state = TalkState::default();
    assert!(state.start_asset(&talk_request(0), asset, 0, 7)?);
    state.runtime.set_jump_defer(true);
    let mut pending = None;
    for tick in 1..=4 {
        state.step_with(1.0, tick, false, false, &mut NoVoiceSink)?;
        if let Some(request) = state.runtime.take_pending_jump() {
            pending = Some(request);
            break;
        }
    }
    let request = pending.expect("Jump callback was reached");
    assert_eq!(request.condition, 3);
    assert_eq!(request.operand, 0x1122_3344_5566_7788);
    assert_eq!(request.target, target);
    let mut false_branch = state.clone();
    false_branch.resume_jump(None, 5, &mut NoVoiceSink)?;
    assert_eq!(false_branch.packet_index, 0);
    let mut restored = state.clone();
    // Any target is stored in the message data's sentence pointer: four bytes
    // into the sentence record, the reader decodes from its glyph-count
    // halfword.
    let mut inside = state.clone();
    inside.resume_jump(Some(request.target + 4), 5, &mut NoVoiceSink)?;
    assert_eq!(inside.stream_packet_index, 1);
    assert_eq!(inside.jump_stream, Some(16));
    state.resume_jump(Some(request.target), 5, &mut NoVoiceSink)?;
    assert_eq!(state.jump_stream, None, "a record boundary keeps the walk");
    restored.resume_jump(Some(request.target), 5, &mut NoVoiceSink)?;
    assert_eq!(
        state.runtime.snapshot(5),
        restored.runtime.snapshot(5),
        "a checkpoint before Jump resolves to the same same-Run page"
    );
    assert_eq!(
        state.packet_index, 0,
        "dialogue runtime+B8 remains the selected packet"
    );
    assert_eq!(state.stream_packet_index, 1);
    assert!(state.runtime.window_open());
    assert!(
        state
            .events
            .iter()
            .any(|event| matches!(event, MessageEvent::PageStarted { .. }))
    );
    Ok(())
}

#[test]
fn balloon_jitter_advances_the_shared_knuth_stream_and_restores() {
    use lycoris_engine::message::balloon::{BalloonKind, BalloonRuntime};
    use lycoris_engine::rng::EngineRandom;

    let option = stream(&[&glyph(0x0060), &END]);
    let bytes = stream(&[&option, &option]);
    let mut balloon = BalloonRuntime::new();
    balloon.open(BalloonKind::Balloon, 1, 0, 0, 2, vec![], &bytes, 0, 0);
    let mut shared = EngineRandom::from_seed(17);
    let mut expected = shared.clone();
    balloon.set_random_state(&shared);
    balloon.run_to(1.0, None, None, None);
    balloon.copy_random_state_to(&mut shared);
    for _ in 0..6 {
        expected.draw();
    }
    assert_eq!(
        shared.state(),
        expected.state(),
        "two frames draw x/y/period"
    );

    let mut restored_balloon = balloon.clone();
    let mut restored_shared = shared.clone();
    balloon.set_random_state(&shared);
    restored_balloon.set_random_state(&restored_shared);
    balloon.run_to(1.0, None, None, None);
    restored_balloon.run_to(1.0, None, None, None);
    balloon.copy_random_state_to(&mut shared);
    restored_balloon.copy_random_state_to(&mut restored_shared);
    assert_eq!(shared.state(), restored_shared.state());
    assert_eq!(balloon.publish(), restored_balloon.publish());

    let mut cursor = BalloonRuntime::new();
    cursor.open(BalloonKind::Cursor, 1, 0, 0, 2, vec![[0, 0]; 2], &[], 0, 0);
    cursor.set_random_state(&shared);
    cursor.run_to(1.0, None, None, None);
    let before = shared.state();
    cursor.copy_random_state_to(&mut shared);
    assert_eq!(
        shared.state(),
        before,
        "cursor-only selection draws no jitter"
    );
}

/// A newline returns the pen to the line-start x, which an absolute `04` sets
/// and a relative `04` moves by its x; it starts at the page origin.
#[test]
fn a_newline_returns_to_the_line_start_that_04_set() -> io::Result<()> {
    let mut relative = position(8, 0);
    relative[1] = 0x21;
    let raw = packet_bytes(
        4,
        &[],
        &stream(&[
            &sentence(0, 4),
            &glyph(0x0060),
            &NEWLINE,
            &position(40, 10),
            &glyph(0x0060),
            &NEWLINE,
            &glyph(0x0060),
            &relative,
            &NEWLINE,
            &glyph(0x0060),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let Some(page) = packet.layout(0, [11, 22], &FixedPitch) else {
        panic!("no page 0");
    };
    let starts: Vec<i32> = page
        .lines
        .iter()
        .filter(|line| line.glyph_count > 0)
        .map(|line| line.x)
        .collect();
    assert_eq!(starts, [11, 40, 40, 48]);
    Ok(())
}

/// Each jitter step is the draw in -300..300 divided by 100 as an integer,
/// truncated toward zero, so the offset stays a whole number below 5.
#[test]
fn balloon_jitter_moves_in_whole_steps() {
    use lycoris_engine::message::balloon::{BalloonKind, BalloonRuntime};
    use lycoris_engine::rng::EngineRandom;

    let option = stream(&[&glyph(0x0060), &END]);
    let bytes = stream(&[&option, &option]);
    let mut balloon = BalloonRuntime::new();
    balloon.open(BalloonKind::Balloon, 1, 0, 0, 2, vec![], &bytes, 0, 0);
    let mut shared = EngineRandom::from_seed(17);
    let mut moved = false;
    for _ in 0..40 {
        balloon.set_random_state(&shared);
        balloon.run_to(1.0, None, None, None);
        balloon.copy_random_state_to(&mut shared);
        let Some(live) = balloon.publish().live else {
            panic!("the balloon closed");
        };
        for frame in &live.frames {
            for offset in frame.jitter {
                assert_eq!(offset, offset.trunc(), "{:?}", frame.jitter);
                assert!(offset.abs() < 5.0);
                moved |= offset != 0.0;
            }
        }
    }
    assert!(moved);
}

/// The talk latches Cross once per frame; only the text skip and the
/// command-exit wait clear it. A key-wait that begins after other tokens of
/// that frame still sees it and ends at once.
#[test]
fn the_trigger_stays_latched_across_the_tokens_of_one_run() -> io::Result<()> {
    // ProhibitSkip first, so Process leaves Cross in the latch.
    let prohibit_skip = [0x0f, 0x23, 1, 0, 0, 0];
    let raw = packet_bytes(
        1,
        &[(1, 0)],
        &stream(&[
            &prohibit_skip,
            &sentence(0, 1),
            &speed(0x0100),
            &glyph(0x0060),
            &wait(0xFFFF, 3),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;

    // Without a press the wait holds.
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    assert!(talk.waiting(), "the glyph and the wait's start share Run 2");

    // Cross on the Run that types the glyph and starts the wait.
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    talk.step(&packet, &FixedPitch, PadInput::press())?;
    assert!(!talk.waiting(), "the wait saw the frame's latch");
    assert_eq!(talk.window_state(), WindowState::Ended);
    Ok(())
}
