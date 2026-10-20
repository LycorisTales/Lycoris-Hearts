use lycoris_engine::message::{
    AttachMode, Dimensions, FixedPitch, LaidPage, MessageAsset, MessagePacket, NameSource,
    NameWindow, PadInput, PageStyle, SpacingTable, TalkConfig, TalkRuntime, WindowState, centre_x,
    glyph_box,
    layout::DrawKind,
    line_height,
    talk::{BustupAction, MessageEvent, VoiceSink, slot},
    tokens::walk_tokens,
};
use lycoris_formats::rmf::{self, GlyphTable, Limits as RmfLimits, Options, Rmf};
use std::io;
use std::path::{Path, PathBuf};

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
fn name_window(selector: u16, mode: u16, y: i16, message: u16) -> Vec<u8> {
    let mut out = vec![0x0e, 0x4e];
    out.extend_from_slice(&selector.to_le_bytes());
    out.extend_from_slice(&mode.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    out.extend_from_slice(&message.to_le_bytes());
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

// ------------------------------------------------------------ tokenisation --

#[test]
fn a_word_is_a_record_iff_its_low_byte_is_below_ten_hex() -> io::Result<()> {
    let bytes = stream(&[&SPACE, &NEWLINE, &glyph(0x0010), &glyph(0x4010), &END]);
    let tokens = walk_tokens(&bytes, 0, TOKEN_LIMIT)?;
    assert_eq!(tokens.len(), 5);
    assert_eq!(tokens[0].opcode(), Some(0x01), "id 1 is the space built-in");
    assert_eq!(tokens[1].opcode(), Some(0x0a), "id 10 is the newline");
    assert_eq!(tokens[2].glyph(), Some(0x0010));
    assert_eq!(tokens[3].glyph(), Some(0x4010));
    assert!(tokens[4].is_end());
    // The walk stops after the first opcode-0 record; padding past it is not
    // part of the message.
    let padded = stream(&[&glyph(0x0020), &END, &glyph(0x0021), &glyph(0x0022)]);
    assert_eq!(walk_tokens(&padded, 0, TOKEN_LIMIT)?.len(), 2);
    Ok(())
}

#[test]
fn record_sizes_and_dispatch_follow_the_engine() -> io::Result<()> {
    let bytes = stream(&[&sentence(3, 7), &speed(0x0300), &SPACE, &END]);
    let tokens = walk_tokens(&bytes, 0, TOKEN_LIMIT)?;
    assert_eq!(tokens[0].raw.len(), 6);
    assert_eq!(tokens[0].dispatch(), Some(0x25));
    assert_eq!(tokens[1].raw.len(), 4);
    assert_eq!(tokens[1].dispatch(), Some(0x07));
    assert_eq!(tokens[2].raw.len(), 2);
    // A record whose declared size runs past the stream is kept and reported.
    let short = [0x0f, 0x25, 0x00];
    let tokens = walk_tokens(&short, 0, TOKEN_LIMIT)?;
    assert_eq!(tokens.len(), 1);
    assert!(tokens[0].truncated());
    Ok(())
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
fn the_console_reveal_grid_is_three_at_once_then_one_every_three() -> io::Result<()> {
    // "Jack's ready at last." in shape: four glyphs, a space, six glyphs, a
    // space, two glyphs, a space, five glyphs — with a colour record and a
    // newline dropped in, neither of which may cost a Run.
    let mut body: Vec<u8> = stream(&[&sentence(0, 18), &speed(0x0300)]);
    let mut drawn = 0usize;
    for run_length in [4usize, 6, 2, 6] {
        if drawn > 0 {
            body.extend_from_slice(&SPACE);
            drawn += 1;
        }
        for _ in 0..run_length {
            body.extend_from_slice(&glyph(0x0060 + drawn as u16));
            drawn += 1;
        }
    }
    body.extend_from_slice(&wait(60, 3));
    body.extend_from_slice(&END);
    let raw = packet_bytes(18, &[(280, 0)], &body);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let frames = run(&packet, 60)?;
    for (index, frame) in frames.iter().enumerate() {
        // `index` is Runs after the window opened, minus one: `run` steps
        // before it samples, so `frames[0]` is the open Run itself.
        let expected = match index {
            0 => 0,
            _ => (3 + (index - 1) / 3).min(drawn),
        };
        assert_eq!(
            frame.0, expected,
            "Run {index} after the window opened: the console's grid is 3 at \
             once and then one token every 0x300/256 = 3 Runs"
        );
    }
    assert_eq!(drawn, 21, "eighteen glyphs and three spaces");
    // The last token comes out 1 + 3 * (21 - 3) = 55 Runs after the open, the
    // console's own 56 - 1 (its HUD frame leads this runtime's open Run by
    // one; see the report's section on the alignment).
    assert_eq!(frames[55].0, 21);
    assert_eq!(frames[54].0, 20);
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
fn the_message_speed_config_consumes_glyphs_without_changing_the_step() -> io::Result<()> {
    let raw = typing_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let sample = |message_speed: u8, voice_state_page: bool| -> io::Result<Vec<usize>> {
        let mut config = TalkConfig {
            message_speed,
            ..TalkConfig::default()
        };
        config.sync = 1.0;
        let mut talk = TalkRuntime::new(config);
        assert!(talk.start(&packet));
        let mut out = Vec::new();
        let mut voice = ScriptedSlot::new(if voice_state_page {
            vec![slot::ALLOCATED; 64]
        } else {
            Vec::new()
        });
        for _ in 0..10 {
            talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
            out.push(talk.revealed());
        }
        Ok(out)
    };
    let drawn = sample(0, false)?;
    assert_eq!(&drawn[..8], &[0, 3, 3, 3, 4, 4, 4, 5], "field 0 draws");
    assert_eq!(sample(1, false)?, drawn, "field 1 takes the same arm");
    let hidden = sample(3, false)?;
    assert_eq!(
        hidden,
        [0, 0, 0, 0, 1, 1, 1, 1, 1, 1],
        "field 3 consumes every glyph without drawing it, at the unchanged three-Run step; the page's one `01` space still draws, because the built-in asks no callback"
    );

    assert_eq!(sample(2, false)?, drawn, "field 2 with no voice draws");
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
    // Native reads the saved bits at each glyph; a change during the page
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
fn text_only_settings_skip_all_rmf_sound_callbacks_and_keep_authored_text_wait() -> io::Result<()> {
    #[derive(Default)]
    struct SoundProbe {
        voices: usize,
        effects: usize,
        asked: usize,
    }
    impl VoiceSink for SoundProbe {
        fn play_voice(&mut self, _: u16) -> bool {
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
fn the_confirm_bit_runs_the_reveal_at_four_characters_a_frame() -> io::Result<()> {
    let mut body: Vec<u8> = stream(&[&sentence(0, 12), &speed(0x0300)]);
    for index in 0..12u16 {
        body.extend_from_slice(&glyph(0x0060 + index));
    }
    body.extend_from_slice(&wait(60, 3));
    body.extend_from_slice(&END);
    let raw = packet_bytes(12, &[(1, 0)], &body);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    talk.step(&packet, &FixedPitch, PadInput::none())?; // the page break
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    assert_eq!(talk.revealed(), 3, "the ordinary budget's first three");

    talk.step(&packet, &FixedPitch, PadInput::press())?;
    assert_eq!(talk.revealed(), 7);
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    assert_eq!(talk.revealed(), 11, "the bit stays down until the dwell");
    Ok(())
}

#[test]
fn a_page_break_costs_exactly_one_frame() -> io::Result<()> {
    let raw = packet_bytes(
        2,
        &[(1, 0)],
        &stream(&[
            &sentence(0, 1),
            &speed(0x0100),
            &glyph(0x0060),
            &wait(3, 0),
            &sentence(0, 1),
            &glyph(0x0061),
            &wait(3, 0),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    assert_eq!(packet.pages.len(), 2);
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    let mut pages = Vec::new();
    for _ in 0..8 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        pages.push((talk.page_index(), talk.revealed()));
    }
    assert_eq!(pages[0], (Some(0), 0), "tick 1: page 0 open, nothing shown");
    assert_eq!(
        pages[1],
        (Some(0), 1),
        "tick 2: page 0's glyph and its dwell"
    );
    assert_eq!(pages[2], (Some(0), 1), "tick 3: still dwelling");
    assert_eq!(
        pages[3],
        (Some(1), 0),
        "tick 4: the dwell expires and the next sentence hands over in the same \
         frame, with nothing of the new page revealed"
    );
    assert_eq!(pages[4], (Some(1), 1), "tick 5: page 1's glyph");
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
fn a_never_timing_out_dwell_waits_for_the_player() -> io::Result<()> {
    let raw = packet_bytes(
        1,
        &[(1, 0)],
        &stream(&[&sentence(0, 1), &glyph(0x0060), &wait(0xFFFF, 3), &END]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    for _ in 0..600 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
    }
    assert!(talk.window_open() && talk.waiting());
    assert_eq!(talk.snapshot(600).wait_remaining, f32::MAX);
    talk.step(&packet, &FixedPitch, PadInput::press())?;
    assert_eq!(talk.window_state(), WindowState::Ended);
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
        "every frame of dialogue runtime+0x128 is paid before the edge word is read"
    );
    assert_eq!(
        talk.selection_result(),
        1,
        "dialogue runtime+0x110 is cursor + 1, which condition 05 reads"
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
fn selection_continues_after_multiple_option_terminators() -> io::Result<()> {
    let choice = [0x0f, 0x24, 0, 0, 2, 0];
    let option_a = stream(&[&glyph(0x0060), &END]);
    let option_b = stream(&[&glyph(0x0061), &END]);
    let raw = packet_bytes(
        2,
        &[],
        &stream(&[
            &sentence(0, 2),
            &speed(0),
            &choice,
            &option_a,
            &option_b,
            &signal(9),
            &glyph(0x0062),
            &wait(1, 0),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    assert_eq!(packet.pages[0].records.signals, vec![9]);
    for second in [false, true] {
        let mut talk = TalkRuntime::new(TalkConfig::default());
        assert!(talk.start(&packet));
        for _ in 0..4 {
            talk.step(&packet, &FixedPitch, PadInput::none())?;
        }
        assert!(talk.balloon.is_live());
        let mut restored = talk.clone();
        if second {
            for runtime in [&mut talk, &mut restored] {
                runtime.set_balloon_input(Some(lycoris_engine::message::WindowInput::Down), None);
                runtime.step(&packet, &FixedPitch, PadInput::none())?;
            }
        }
        for _ in 0..50 {
            for runtime in [&mut talk, &mut restored] {
                runtime
                    .set_balloon_input(Some(lycoris_engine::message::WindowInput::Confirm), None);
                runtime.step(&packet, &FixedPitch, PadInput::none())?;
            }
            if !talk.balloon.is_live() {
                break;
            }
        }
        assert!(!talk.balloon.is_live());
        for _ in 0..3 {
            talk.step(&packet, &FixedPitch, PadInput::none())?;
            restored.step(&packet, &FixedPitch, PadInput::none())?;
        }
        assert_eq!(talk.selection_result(), if second { 2 } else { 1 });
        assert_eq!(talk.snapshot(50).signal, 9);
        assert_eq!(talk.revealed(), 1, "option glyphs are not main text");
        assert_eq!(talk.snapshot(50).signal, restored.snapshot(50).signal);
        assert_eq!(talk.selection_result(), restored.selection_result());
    }
    Ok(())
}

#[test]
fn an_empty_packet_never_opens_the_window() -> io::Result<()> {
    let raw = packet_bytes(0, &[], &END);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    assert!(packet.empty());
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(!talk.start(&packet));
    assert!(!talk.window_open());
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
fn the_glyph_box_is_the_dimension_shifted() -> io::Result<()> {
    assert_eq!(glyph_box(Dimensions::DIALOGUE_2005), [22, 44]);
    assert_eq!(glyph_box(Dimensions::DIALOGUE_JAPANESE), [28, 32]);
    assert_eq!(line_height(Dimensions::DIALOGUE_2005), 44);
    assert_eq!(line_height(Dimensions::DIALOGUE_JAPANESE), 32);
    Ok(())
}

#[test]
fn fixed_pitch_measures_every_token_at_the_default_advance() -> io::Result<()> {
    let raw = packet_bytes(
        4,
        &[(1, 0)],
        &stream(&[
            &sentence(3, 4),
            &dimensions(0x0E66, 0x1000),
            &position(-70, 190),
            &glyph(0x0060),
            &glyph(0x0061),
            &SPACE,
            &glyph(0x0062),
            &glyph(0x0063),
            &wait(60, 3),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let page = packet
        .layout(0, [0, 0], &FixedPitch)
        .ok_or_else(|| invalid("page 0 did not lay out"))?;
    assert_eq!(page.lines.len(), 1);
    let line = &page.lines[0];
    assert_eq!(line.glyph_count, 5, "four glyphs and one space");
    assert_eq!(line.width, 5 * 28);
    assert_eq!(line.centre_x(), centre_x(140));
    assert_eq!(line.centre_x(), -70, "the authored x is the engine centre");
    assert_eq!(line.authored_x, Some(-70));
    assert_eq!(page.drawn, 5);
    // The boxes walk by the advance, and each is 28 x 32 with the `04 20` y as
    // the baseline.
    let first = &line.glyphs[0];
    assert_eq!((first.x, first.y), (-70, 190));
    assert_eq!(line.glyphs[1].x, -70 + 28);
    assert_eq!(line.glyphs[2].kind, DrawKind::Space);
    assert_eq!(line.glyphs[4].x, -70 + 4 * 28);
    Ok(())
}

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

#[test]
fn talk_rmf_decodes_its_argument_byte() -> io::Result<()> {
    use lycoris_engine::commands::DecodedCommand;
    use lycoris_engine::message::{SpeakerEntry, TalkRmfRequest};
    let default = SpeakerEntry {
        character: 280,
        variant: 0,
    };
    // Every shipped `talk_rmf` line is attach mode 2 with argument 0x04.
    let command = DecodedCommand {
        offset: 0,
        header: 0,
        opcode: 0x89,
        argument: 0x04,
        operand_count: 1,
        keep_going: true,
        operands: vec![0x0000_0005],
    };
    let request = TalkRmfRequest::decode(&command, default)?;
    assert_eq!(request.attach_mode, AttachMode::ScriptMessages);
    assert_eq!(request.attach_mode.file_slot(), 2);
    assert_eq!(request.packet, 5);
    assert!(!request.explicit_character);
    assert_eq!(request.character, default);
    assert!(!request.raise_obi && !request.argument5);
    // Bit 0 pulls an explicit character word first, so the packet is word 1.
    let command = DecodedCommand {
        argument: 0x05,
        operands: vec![0x0002_0118, 0x0000_0003],
        ..command
    };
    let request = TalkRmfRequest::decode(&command, default)?;
    assert!(request.explicit_character);
    assert_eq!(request.character.character, 0x0118);
    assert_eq!(request.character.variant, 2);
    assert_eq!(request.packet, 3);
    // Mode 3 is the map's message block, whose packet 0 is the map name.
    let command = DecodedCommand {
        argument: 0x06,
        operands: vec![0],
        ..command
    };
    assert_eq!(
        TalkRmfRequest::decode(&command, default)?.attach_mode,
        AttachMode::MapMessages
    );
    Ok(())
}

#[test]
fn command_8b_arguments_reach_the_bustup_control() -> io::Result<()> {
    use lycoris_engine::message::bustup::{BustupRuntime, FLAG_SLOT_MASK, FLAG_VISIBLE};
    // arg bits: 1 -> slot 1, 6-7 -> mode 1 (create), 4-5 -> variant 1.
    let argument = (1u8 << 1) | (1u8 << 4) | (1u8 << 6);
    assert_eq!((argument >> 1) & 1, 1, "the slot");
    assert_eq!(argument >> 6, 1, "the mode");
    assert_eq!((argument >> 4) & 3, 1, "the variant");

    let mut runtime = BustupRuntime::new();
    let character = lycoris_engine::message::SpeakerEntry {
        character: 1061,
        variant: 0,
    };
    assert!(runtime.disp(
        0,
        character,
        (argument >> 1) & 1,
        argument >> 6,
        (argument >> 4) & 3,
        5.0,
        0x002F_87B0,
        None
    ));
    let (slot, bustup) = runtime
        .search(character)
        .ok_or_else(|| invalid("Create left no bust-up"))?;
    assert_eq!(slot, 1, "SearchBustup finds it in the requested slot");
    assert_eq!(bustup.slot(), 1, "talk bustup+0x10 bits 6-7 hold the slot");
    assert_eq!(
        bustup.pose(),
        1,
        "+0x11 bits 0-1 hold the variant's low pair"
    );
    assert_eq!(bustup.flags & FLAG_SLOT_MASK, 0x40);
    assert!(bustup.flags & FLAG_VISIBLE != 0);

    assert_eq!(runtime.balloon_mirror(character), Some(1));

    // Mode 0 hides without deleting; mode 2 erases after its 2-frame delay.
    runtime.disp(1, character, 1, 0, 0, 5.0, 0x002F_87B0, None);
    assert_eq!(runtime.live(), 1);
    runtime.disp(2, character, 1, 2, 0, 0.0, 0x002F_87B0, None);
    for _ in 0..3 {
        runtime.run(1.0);
    }
    assert_eq!(runtime.live(), 0, "EraseStart(2.0, 0.0) deletes outright");
    Ok(())
}

#[test]
fn bustup_records_publish_exactly_what_the_handlers_do() -> io::Result<()> {
    let mut visible = vec![0x0e, 0x21];
    visible.extend_from_slice(&1u16.to_le_bytes());
    visible.extend_from_slice(&1u16.to_le_bytes());
    let mut direction = vec![0x0e, 0x22];
    direction.extend_from_slice(&1u16.to_le_bytes());
    direction.extend_from_slice(&0u16.to_le_bytes());
    let mut release = vec![0x0e, 0x2d];
    release.extend_from_slice(&1u16.to_le_bytes());
    release.extend_from_slice(&7u16.to_le_bytes());
    let raw = packet_bytes(
        1,
        &[(280, 0)],
        &stream(&[
            &sentence(0, 1),
            &speaker(1, 1),
            &visible,
            &direction,
            &release,
            &speed(0x0100),
            &glyph(0x0060),
            &wait(1, 0),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    for _ in 0..6 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
    }
    let snapshot = talk.snapshot(6);
    let portrait = snapshot
        .portraits
        .first()
        .ok_or_else(|| invalid("no portrait state was published"))?;
    assert!(portrait.visible);
    assert_eq!(portrait.create_parameter, Some(0xFF), "mode 1 passes 0xFF");
    assert_eq!(portrait.release_count, 7);
    assert_eq!(portrait.direction_requests, 1);
    assert_eq!(portrait.position_requests, 0);
    assert!(talk.events().iter().any(|event| matches!(
        event,
        MessageEvent::BustupVisibility {
            action: BustupAction::Create { parameter: 0xFF },
            ..
        }
    )));
    assert!(talk.events().iter().any(|event| matches!(
        event,
        MessageEvent::BustupLookup {
            direction: true,
            ..
        }
    )));
    Ok(())
}

// -------------------------------------------------------------- real assets --

/// Reads only; writes nothing anywhere.
fn game_source() -> io::Result<PathBuf> {
    ["LYCORIS_GAME_SOURCE", "LYCORIS_GAME_PATH"]
        .into_iter()
        .find_map(std::env::var_os)
        .map(PathBuf::from)
        .ok_or_else(|| invalid("set LYCORIS_GAME_SOURCE or LYCORIS_GAME_PATH to the game source"))
}

fn english_options() -> Options {
    Options::default()
}

#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE or LYCORIS_GAME_PATH"]
fn map_name_packets_lay_out_as_one_immediate_simple_page() -> io::Result<()> {
    let path = game_source()?;
    let source = lycoris_formats::source::open_source(
        Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    if !matches!(
        build,
        lycoris_core::GameBuild::Usa | lycoris_core::GameBuild::Debug
    ) {
        println!("skipped: map names are English-table evidence; this source is {build:?}");
        return Ok(());
    }
    let glyphs = rmf::english_glyph_table()?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(
        source.as_ref(),
        lycoris_formats::source::DEFAULT_READ_LIMIT as usize,
    );
    for (map, expected) in [
        (312u32, "Solieu Village"),
        (424, "Path of the Spider"),
        (754, "Jack's Place"),
        (506, "Toilet"),
    ] {
        let address = format!("{}/6~0", map + 206).parse()?;
        let bytes = vfs.read(&address)?;
        let rmf = Rmf::parse(&bytes, english_options(), RmfLimits::default(), &glyphs)?;
        let raw = rmf
            .packets
            .first()
            .map(|packet| packet.raw)
            .ok_or_else(|| invalid("the map archive's slot 6 has no packet 0"))?;
        let packet = MessagePacket::parse(0, raw, PageStyle::default(), TOKEN_LIMIT)?;

        assert!(
            packet.pages.is_empty(),
            "map {map} packet 0 carries no sentence"
        );
        assert!(!packet.starts_with_sentence(), "map {map}");
        let page = packet.simple_page([0, 0], Dimensions::DIALOGUE_2005, &FixedPitch);
        assert_eq!(page.style.speed, 0, "TextOut's parameter is 0: no dwell");
        assert_eq!(page.text(&glyphs), expected, "map {map}");
        assert_eq!(
            page.drawn,
            expected.chars().count(),
            "map {map}: every character is a drawn token"
        );
        // With zero speed the budget gate never stalls, so the whole page is
        // revealed on the first tick.
        assert_eq!(
            page.revealed_glyphs(usize::MAX).count(),
            page.drawn,
            "map {map}: every drawn token is placed"
        );
        // Only an `01` space record skips the sprite pass; a mapped space glyph
        // is an ordinary drawn glyph. Report the split rather than assuming it.
        let spaces = page
            .revealed_glyphs(usize::MAX)
            .filter(|placed| placed.kind == DrawKind::Space)
            .count();
        let sprites = page
            .revealed_glyphs(usize::MAX)
            .filter(|placed| placed.kind == DrawKind::Glyph)
            .count();
        assert_eq!(sprites + spaces, page.drawn, "map {map}");
        assert_eq!(
            spaces,
            expected.chars().filter(|c| *c == ' ').count(),
            "map {map}: every space is an `01` record, which draws nothing"
        );
        assert_eq!(sprites, expected.chars().filter(|c| *c != ' ').count());
    }
    source.validate_revision(&source.revision()?)?;
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE or LYCORIS_GAME_PATH"]
fn the_engine_centre_reproduces_the_authored_line_positions() -> io::Result<()> {
    let path = game_source()?;
    let source = lycoris_formats::source::open_source(
        Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    if !matches!(
        build,
        lycoris_core::GameBuild::Usa | lycoris_core::GameBuild::Debug
    ) {
        println!("skipped: the spacing-table advance is a 2005-build path; source is {build:?}");
        return Ok(());
    }
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    if font.fixed_pitch() {
        println!("skipped: this build has no spacing table");
        return Ok(());
    }
    let metrics = SpacingTable::new(&font);
    let glyphs = GlyphTable::empty();
    let mut files = EventFiles::load(source.as_ref())?;
    let mut checked = 0usize;
    let mut centred = 0usize;
    let mut mismatched = Vec::new();
    for script in files.scripts(source.as_ref(), 500)? {
        let Some(bytes) = files.message_payload(source.as_ref(), 500, script)? else {
            continue;
        };
        let rmf = Rmf::parse(&bytes, english_options(), RmfLimits::default(), &glyphs)?;
        for (index, entry) in rmf.packets.iter().enumerate() {
            if entry.offset.is_none() {
                continue;
            }
            let packet = MessagePacket::parse(index, entry.raw, PageStyle::default(), TOKEN_LIMIT)?;
            for page in 0..packet.pages.len() {
                let spec = &packet.pages[page];
                // Ruby runs and pages the compiler has already centred are not
                // in the population the audit measured, and a selection page's
                // options are drawn in a separate balloon message.
                if spec.records.selection {
                    continue;
                }
                let Some(laid) = packet.layout(page, [0, 0], &metrics) else {
                    continue;
                };
                for line in &laid.lines {
                    let (Some(authored), false) = (line.authored_x, line.ruby) else {
                        continue;
                    };
                    if !line.measured() {
                        continue;
                    }
                    checked += 1;
                    if authored == line.centre_x() {
                        centred += 1;
                    } else if mismatched.len() < 8 {
                        mismatched.push((script, index, page, authored, line.centre_x()));
                    }
                }
            }
        }
    }
    println!("event file 500: {centred} of {checked} lines sit at the engine centre");
    assert!(
        checked >= 400,
        "expected the audit's ~439 lines, saw {checked}"
    );
    assert_eq!(
        centred, checked,
        "lines away from the engine centre: {mismatched:?}"
    );
    Ok(())
}

// ------------------------------------------------------- the event-file chain --

struct EventFiles {
    index: Vec<u8>,
    region: u64,
}

impl EventFiles {
    fn load(source: &dyn lycoris_formats::source::AssetSource) -> io::Result<Self> {
        let size = source.size(lycoris_core::DiskIndex(5))?;
        let index = source.read_range(lycoris_core::DiskIndex(5), 0, size)?;
        lycoris_formats::kods::Kods::parse(&index, 0)?;
        Ok(Self {
            index,
            region: source.size(lycoris_core::DiskIndex(186)).unwrap_or(0),
        })
    }
    fn record(
        &self,
        source: &dyn lycoris_formats::source::AssetSource,
        file: u32,
    ) -> io::Result<Option<Vec<u8>>> {
        let base = lycoris_formats::kods::Kods::parse(&self.index, 0)?
            .internal_address(0)?
            .ok_or_else(|| invalid("datacenter index slot 0 is empty"))?;
        let Some(span) = lycoris_formats::kods::Kods::parse(&self.index, base)?
            .external_span(file as usize, self.region)?
        else {
            return Ok(None);
        };
        if span.end <= span.start {
            return Ok(None);
        }
        Ok(Some(source.read_range(
            lycoris_core::DiskIndex(186),
            span.start,
            span.end - span.start,
        )?))
    }
    fn scripts(
        &mut self,
        source: &dyn lycoris_formats::source::AssetSource,
        file: u32,
    ) -> io::Result<Vec<u32>> {
        let Some(record) = self.record(source, file)? else {
            return Ok(Vec::new());
        };
        let kods = lycoris_formats::kods::Kods::parse(&record, 0)?;
        let mut out = Vec::new();
        for slot in 0..kods.count {
            if kods.internal_address(slot)?.is_some() {
                out.push(u32::try_from(slot).map_err(|_| invalid("script number overflows"))?);
            }
        }
        Ok(out)
    }
    /// Inner `Kods` member 1: the script's own `RMF1`.
    fn message_payload(
        &mut self,
        source: &dyn lycoris_formats::source::AssetSource,
        file: u32,
        script: u32,
    ) -> io::Result<Option<Vec<u8>>> {
        use lycoris_formats::{kods::Kods, slz};
        let Some(record) = self.record(source, file)? else {
            return Ok(None);
        };
        let kods = Kods::parse(&record, 0)?;
        if script as usize >= kods.count {
            return Ok(None);
        }
        let Some(offset) = kods.internal_address(script as usize)? else {
            return Ok(None);
        };
        let block = record
            .get(offset..)
            .ok_or_else(|| invalid("script member outside the record"))?;
        let header = slz::Header::parse(block)?;
        let end = 16usize
            .checked_add(header.compressed_size as usize)
            .ok_or_else(|| invalid("SLZ extent overflow"))?;
        let payload = block
            .get(16..end)
            .ok_or_else(|| invalid("truncated SLZ member"))?;
        let mut scratch = Vec::new();
        let payload = if header.encrypted {
            scratch.extend_from_slice(payload);
            slz::decrypt(&mut scratch);
            scratch.as_slice()
        } else {
            payload
        };
        let inner = slz::decode_payload(
            payload,
            header.mode,
            header.raw_size as usize,
            16 * 1024 * 1024,
        )?;
        let inner_kods = Kods::parse(&inner, 0)?;
        let slices = inner_kods.internal_slices()?;
        let Some(entry) = slices.iter().find(|slice| slice.slot == 1) else {
            return Ok(None);
        };
        let bytes = inner
            .get(entry.offset..entry.offset + entry.bytes)
            .ok_or_else(|| invalid("message member outside the decoded record"))?;
        if bytes.get(..4) != Some(b"RMF1") {
            return Ok(None);
        }
        Ok(Some(bytes.to_vec()))
    }
}

// ------------------------------------------------------------- the savestate --

const GP_TALK: usize = 0x003B_2CF0;

const GP_TEXT_MESSAGE: usize = 0x003B_2CD0;
const CTALK_VTABLE: u32 = 0x0016_13A0;

fn word(memory: &[u8], address: usize) -> io::Result<u32> {
    memory
        .get(address..address + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| invalid("address outside EE RAM"))
}
fn half_at(memory: &[u8], address: usize) -> io::Result<u16> {
    memory
        .get(address..address + 2)
        .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
        .map(u16::from_le_bytes)
        .ok_or_else(|| invalid("address outside EE RAM"))
}
fn byte_at(memory: &[u8], address: usize) -> io::Result<u8> {
    memory
        .get(address)
        .copied()
        .ok_or_else(|| invalid("address outside EE RAM"))
}
fn float_at(memory: &[u8], address: usize) -> io::Result<f32> {
    Ok(f32::from_bits(word(memory, address)?))
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn savestate_five_has_a_live_talk_state_that_matches_its_own_rmf() -> io::Result<()> {
    let memory = crate::common::references::read("scripted-camera/eeMemory.bin")?;
    let talk = word(&memory, GP_TALK)? as usize;
    if talk == 0 || talk >= memory.len() || word(&memory, talk)? != CTALK_VTABLE {
        println!(
            "skipped: [{GP_TALK:#x}] is not the debug build's dialogue runtime (vtable {CTALK_VTABLE:#x}); this savestate is a different build"
        );
        return Ok(());
    }

    let file_slot = byte_at(&memory, talk + 0xB5)? as i8;
    let packet_index = half_at(&memory, talk + 0xB8)?;
    let text_slot = word(&memory, talk + 0x24)? as i32;
    assert_eq!(
        file_slot, 2,
        "dialogue runtime+0xB5: AttachMessageData mode 2's slot"
    );
    assert_eq!(file_slot, AttachMode::ScriptMessages.file_slot());
    assert_eq!(packet_index, 3, "dialogue runtime+0xB8");
    assert_eq!(text_slot, 2, "dialogue runtime+0x24");
    assert_eq!(
        byte_at(&memory, talk + 0x28)?,
        0,
        "dialogue runtime+0x28: still running"
    );
    assert_eq!(
        byte_at(&memory, talk + 0x2B)?,
        1,
        "dialogue runtime+0x2B: a voice is playing"
    );
    assert_eq!(
        byte_at(&memory, talk + 0x10A)? & 2,
        2,
        "dialogue runtime+0x10A bit 1: a 0F 20 wait is running"
    );
    assert_eq!(
        byte_at(&memory, talk + 0x1B8)?,
        1,
        "dialogue runtime+0x1B8: one speaker"
    );
    assert_eq!(
        half_at(&memory, talk + 0x114)?,
        0,
        "dialogue runtime+0x114: no signal yet"
    );
    let dwell = float_at(&memory, talk + 0x118)?;
    assert_eq!(
        byte_at(&memory, talk + 0x11C)?,
        1,
        "dialogue runtime+0x11C = flags & 0xFD"
    );

    // --- The attached RMF, read out of the same memory.
    let base = word(&memory, talk + 0xAC)? as usize;
    let packet_count = word(&memory, talk + 0xB0)?;
    assert_eq!(packet_count, 12, "dialogue runtime+0xB0");
    let size = 0x18 + word(&memory, base + 0x0C)? as usize;
    let bytes = memory
        .get(base..base + size)
        .ok_or_else(|| invalid("the attached RMF is outside EE RAM"))?;
    let glyphs = GlyphTable::empty();
    let rmf = Rmf::parse(bytes, english_options(), RmfLimits::default(), &glyphs)?;
    assert_eq!(rmf.header.packet_count, packet_count);
    assert!(rmf.diagnostics.is_empty(), "{:?}", rmf.diagnostics);
    let entry = rmf
        .packets
        .get(usize::from(packet_index))
        .ok_or_else(|| invalid("the live packet index is past the table"))?;
    let packet_offset = entry
        .offset
        .ok_or_else(|| invalid("the live packet is marked absent"))?
        as usize;
    let packet = MessagePacket::parse(
        usize::from(packet_index),
        entry.raw,
        PageStyle::default(),
        TOKEN_LIMIT,
    )?;
    assert_eq!(packet.glyph_count, 12, "packet+0x00");
    assert_eq!(packet.speakers.len(), 1);
    assert_eq!(
        packet.speakers[0].character, 280,
        "the packet's one speaker is roster record 280"
    );
    assert_eq!(packet.pages.len(), 1);
    assert!(packet.starts_with_sentence());

    // --- The live `_MES_DATA`, and where the typewriter stands.
    let text_message = word(&memory, GP_TEXT_MESSAGE)? as usize;
    let slot = usize::try_from(text_slot).map_err(|_| invalid("no live text slot"))?;
    let mes = word(&memory, text_message + 4 * slot)? as usize;
    let cursor = word(&memory, mes + 0x34)? as usize;
    let offset = cursor
        .checked_sub(base + packet_offset)
        .ok_or_else(|| invalid("mes+0x34 is before the live packet"))?;
    let token = packet
        .tokens
        .iter()
        .find(|token| token.offset == offset)
        .ok_or_else(|| {
            invalid(format!(
                "mes+0x34 lands at {offset}, not on a token boundary"
            ))
        })?;
    assert_eq!(
        token.dispatch(),
        Some(0x20),
        "the typewriter has reached the page's 0F 20 dwell"
    );
    let spec = &packet.pages[0];
    assert_eq!(
        spec.records.wait,
        Some((60, 3)),
        "the page's dwell record is 60 frames, flags 3"
    );
    assert_eq!(
        dwell, 60.0,
        "dialogue runtime+0x118 still holds the latched duration: +0x2B is 1, so the voice-sync arm returns before the countdown"
    );
    assert_eq!(
        spec.records.voice,
        Some((0x1F, 4)),
        "the page plays voice clip 4 on the 0x1F channel, which is what the dwell syncs to"
    );
    assert_eq!(spec.records.speaker_selector, Some(1));
    assert_eq!(
        spec.records.name_mode,
        Some(1),
        "the plate draws the roster name"
    );

    // The template fields the page's own records set, byte for byte.
    assert_eq!(
        word(&memory, mes)?,
        0x805F_696A,
        "mes+0x00: the 02 20 colour"
    );
    assert_eq!(word(&memory, mes + 0x04)?, 0, "mes+0x04: no shadow sprite");
    assert_eq!(
        word(&memory, mes + 0x08)?,
        50,
        "mes+0x08: the dialogue-text priority"
    );
    assert_eq!(byte_at(&memory, mes + 0x0C)?, 1, "mes+0x0C: font page 1");
    assert_eq!(
        byte_at(&memory, mes + 0x0F)? & 4,
        4,
        "mes+0x0F bit 2: WaitCommandInit's unlimited layout"
    );
    assert_eq!(half_at(&memory, mes + 0x10)?, 0x0B33, "mes+0x10");
    assert_eq!(half_at(&memory, mes + 0x12)?, 0x1666, "mes+0x12");
    assert_eq!(
        word(&memory, mes + 0x20)?,
        0x0300,
        "mes+0x20: three frames per character"
    );
    assert_eq!(
        word(&memory, mes + 0x24)?,
        0x0300,
        "mes+0x24 refreshes from +0x20"
    );
    assert_eq!(
        word(&memory, mes + 0x30)? as usize,
        talk,
        "mes+0x30 is the dialogue runtime callback object"
    );
    let origin = [
        i32::from(half_at(&memory, mes + 0x18)? as i16),
        i32::from(half_at(&memory, mes + 0x1A)? as i16),
    ];
    let pen = [
        i32::from(half_at(&memory, mes + 0x14)? as i16),
        i32::from(half_at(&memory, mes + 0x16)? as i16),
    ];
    assert_eq!(origin, [-78, 190], "mes+0x18/+0x1A: the 04 20 position");
    assert_eq!(pen[1], 190, "the pen never left the baseline");

    // The decoded page must agree with all of that.
    let style = packet.pages[0].style;
    let laid_default = packet
        .layout(0, origin, &FixedPitch)
        .ok_or_else(|| invalid("page 0 did not lay out"))?;
    assert_eq!(laid_default.style.colour, 0x805F_696A);
    assert_eq!(laid_default.style.speed, 0x0300);
    assert_eq!(laid_default.style.font_page, 1);
    assert_eq!(
        laid_default.style.dimensions,
        Dimensions::DIALOGUE_2005,
        "the page's 03 20"
    );
    assert_eq!(laid_default.drawn, 13, "twelve glyphs and one 01 space");
    assert_eq!(
        u32::try_from(laid_default.drawn - 1).unwrap_or(0),
        packet.glyph_count,
        "packet+0x00 counts glyphs only; the space takes the record path"
    );
    let _ = style;

    // With the disc's own spacing table the line's measured width must land the
    // pen exactly where the console left it, and the authored x must be the
    // engine centre of that width.
    let path = game_source()?;
    let source = lycoris_formats::source::open_source(
        Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    if !matches!(
        build,
        lycoris_core::GameBuild::Usa | lycoris_core::GameBuild::Debug
    ) {
        println!("note: the spacing check needs the English font; source is {build:?}");
        return Ok(());
    }
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let laid = packet
        .layout(0, origin, &SpacingTable::new(&font))
        .ok_or_else(|| invalid("page 0 did not lay out with the disc spacing"))?;
    let line = laid
        .lines
        .first()
        .ok_or_else(|| invalid("the page laid out with no line"))?;
    assert!(line.measured(), "unmeasured glyphs: {:?}", line.unmapped);
    assert_eq!(
        line.x + line.width,
        pen[0],
        "the summed advances must land on the console's own mes+0x14"
    );
    assert_eq!(
        line.authored_x,
        Some(line.centre_x()),
        "the authored 04 20 x is -(width >> 1)"
    );
    Ok(())
}

/// A `MessageSnapshot` is the message half of the tick publication and carries
/// no borrow of the packet, so a session can hand it to the overlay pass.
#[test]
fn the_snapshot_is_the_publication_contract() -> io::Result<()> {
    let raw = typing_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    assert!(talk.start(&packet));
    for tick in 1..=4u64 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        let snapshot = talk.snapshot(tick);
        assert_eq!(snapshot.tick, tick);
        assert!(snapshot.window_open());
        assert_eq!(snapshot.file_slot, 2);
        assert_eq!(snapshot.total, 6, "five glyphs and one space");
        assert!(snapshot.revealed <= snapshot.total);
    }
    // The snapshot outlives the runtime borrow: it owns its portrait vector.
    let snapshot = talk.snapshot(4);
    drop(talk);
    assert_eq!(snapshot.portraits.len(), 1);
    assert_eq!(snapshot.style.dimensions, Dimensions::DIALOGUE_2005);
    let _: LaidPage = LaidPage::default();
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
    fn play_voice(&mut self, _page_voice: u16) -> bool {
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

fn run_voiced(answers: Vec<u32>) -> io::Result<(usize, f32)> {
    let raw = voiced_packet();
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    let mut voice = ScriptedSlot::new(answers);
    assert!(talk.start(&packet));
    let mut ticks = 0usize;
    let mut latched = 0.0f32;
    while talk.window_open() && ticks < 4000 {
        talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
        ticks += 1;
        if talk.waiting() && latched == 0.0 {
            latched = talk.snapshot(ticks as u64).wait_remaining;
        }
    }
    Ok((ticks, latched))
}

/// A two-lane sink for the dual-language recording mode: the first lane's
/// answers, and a second lane that stays `ALLOCATED` for `second` Runs.
struct DualSlot {
    first: Vec<u32>,
    asked: usize,
    /// Runs the second lane still holds. `None` is no second lane at all,
    /// which is what every ordinary sink answers and what makes the predicate
    /// the console's single-lane one.
    second: Option<u32>,
}

impl VoiceSink for DualSlot {
    fn play_voice(&mut self, _page_voice: u16) -> bool {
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
fn the_dual_lane_fold_holds_while_either_lane_is_in_use() {
    use lycoris_engine::message::talk::dual_lane_answer;
    assert_eq!(dual_lane_answer(slot::FREE, slot::FREE), slot::FREE);
    assert_eq!(
        dual_lane_answer(slot::ALLOCATED, slot::FREE),
        slot::ALLOCATED
    );
    assert_eq!(
        dual_lane_answer(slot::FREE, slot::ALLOCATED),
        slot::ALLOCATED
    );
    assert_eq!(dual_lane_answer(slot::LOADING, slot::FREE), slot::LOADING);
    assert_eq!(dual_lane_answer(slot::FREE, slot::LOADING), slot::LOADING);
    assert_eq!(
        dual_lane_answer(slot::ALLOCATED, slot::LOADING),
        slot::LOADING
    );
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
fn a_voiced_page_parks_on_the_loading_slot_and_again_on_the_allocated_one() -> io::Result<()> {
    // Nine Runs of load (answer 3), then twenty of body (answer 1), then the
    // record is freed.
    let mut answers = vec![slot::LOADING; 9];
    answers.extend(std::iter::repeat_n(slot::ALLOCATED, 20));
    let (ticks, latched) = run_voiced(answers)?;
    assert_eq!(
        latched, 60.0,
        "the record's own 60 is latched and never counted down while the slot is busy ( both return before)"
    );

    assert_eq!(ticks, 1 + 29 + 42 + 1);
    Ok(())
}

#[test]
fn an_allocated_slot_does_not_release_the_dwell() -> io::Result<()> {
    let (busy, _) = run_voiced(vec![slot::ALLOCATED; 30])?;
    let (free, _) = run_voiced(Vec::new())?;
    assert_eq!(busy, 1 + 30 + 42 + 1, "thirty Runs of allocated record");
    assert_eq!(
        free, 44,
        "a slot that is already free takes the 42.0f store on the first ask: 1 + 0 + 42 + 1"
    );
    assert!(
        busy > free,
        "an allocated record must hold the page; reading only bit 1 made these equal"
    );
    Ok(())
}

#[test]
fn a_dwell_without_flags_bit_one_ignores_the_allocated_slot() -> io::Result<()> {
    let raw = packet_bytes(
        1,
        &[(280, 0)],
        &stream(&[
            &sentence(0, 1),
            &speed(0x0100),
            &play_se(0x1F, 4),
            &glyph(0x0060),
            &wait(60, 1),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    // The slot never frees, but only its bit 1 can park this page.
    let mut voice = ScriptedSlot::new(vec![slot::ALLOCATED; 4000]);
    assert!(talk.start(&packet));
    let mut ticks = 0usize;
    while talk.window_open() && ticks < 400 {
        talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
        ticks += 1;
    }
    assert_eq!(
        ticks, 62,
        "the authored 60-frame countdown, as at 0x00317350"
    );
    Ok(())
}

#[test]
fn a_loading_slot_parks_a_page_whose_flags_lack_bit_one() -> io::Result<()> {
    let raw = packet_bytes(
        1,
        &[(280, 0)],
        &stream(&[
            &sentence(0, 1),
            &speed(0x0100),
            &play_se(0x1F, 4),
            &glyph(0x0060),
            &wait(60, 1),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    let mut voice = ScriptedSlot::new(vec![slot::LOADING; 25]);
    assert!(talk.start(&packet));
    let mut ticks = 0usize;
    while talk.window_open() && ticks < 400 {
        talk.step_with(&packet, &FixedPitch, PadInput::none(), &mut voice)?;
        ticks += 1;
    }

    assert_eq!(ticks, 62 + 25);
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

// ------------------------------------------------ the provider's own metrics --

struct NoFontProvider;
impl lycoris_engine::world::EventAssets for NoFontProvider {}

/// A provider that answers the font it was handed.
struct FontProvider(std::sync::Arc<lycoris_formats::font::Font>);
impl lycoris_engine::world::EventAssets for FontProvider {
    fn glyph_metrics(&mut self) -> io::Result<lycoris_engine::message::FontMetrics> {
        Ok(lycoris_engine::message::FontMetrics::Attached(
            std::sync::Arc::clone(&self.0),
        ))
    }
}

fn talk_request(packet: u16) -> lycoris_engine::message::TalkRmfRequest {
    lycoris_engine::message::TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: lycoris_engine::message::SpeakerEntry {
            character: 0,
            variant: 0,
        },
        explicit_character: false,
        packet,
        raise_obi: false,
        argument5: false,
    }
}

fn three_glyph_packet() -> Vec<u8> {
    let stream = [
        sentence(0, 3),
        speed(0),
        glyph(0x0041),
        glyph(0x0053),
        glyph(0x0060),
        vec![0x00, 0x00],
    ]
    .concat();
    packet_bytes(3, &[(1, 0)], &stream)
}

/// What one `TalkState` run reports: why it had no spacing table (if it had
/// none), each placed token's pen and advance, and the first line's run width.
struct PlacedRun {
    reason: Option<String>,
    placed: Vec<(i32, i32)>,
    width: i32,
}

/// Run one `TalkState` against a provider until its page is laid.
fn placed_run(
    assets: &mut dyn lycoris_engine::world::EventAssets,
    bytes: Vec<u8>,
) -> io::Result<PlacedRun> {
    use lycoris_engine::world::talk::TalkState;
    let mut state = TalkState::default();
    let reason = state.attach_font(assets);
    assert!(
        state.attach_font(assets).is_none(),
        "load basic font data is guarded by [this+0x424]: asked exactly once"
    );
    let bytes: std::sync::Arc<[u8]> = std::sync::Arc::from(bytes.into_boxed_slice());
    assert!(state.start(&talk_request(0), bytes, 0, 1)?);
    for tick in 1..=4u64 {
        state.step(1.0, tick, false)?;
    }
    let page = state
        .runtime
        .page()
        .ok_or_else(|| invalid("the packet's first page was never laid"))?;
    let placed = page
        .lines
        .iter()
        .flat_map(|line| line.glyphs.iter())
        .map(|glyph| (glyph.x, glyph.advance))
        .collect::<Vec<_>>();
    let width = page
        .lines
        .first()
        .map(|line| line.width)
        .ok_or_else(|| invalid("the laid page has no line"))?;
    Ok(PlacedRun {
        reason,
        placed,
        width,
    })
}

#[test]
fn talk_state_resolves_current_character_in_the_rmf_speaker_table() -> io::Result<()> {
    use lycoris_engine::world::talk::TalkState;
    let bytes = packet_bytes(
        1,
        &[(0x26AC, 7)],
        &stream(&[
            &sentence(0, 1),
            &speaker(1, 1),
            &speed(0),
            &glyph(0x0041),
            &END,
        ]),
    );
    let mut state = TalkState::default();
    let bytes: std::sync::Arc<[u8]> = std::sync::Arc::from(bytes.into_boxed_slice());
    assert!(state.start(&talk_request(0), bytes, 0, 3)?);
    assert_eq!(state.speakers[0].character, 3);
    assert_eq!(state.speakers[0].variant, 7);
    Ok(())
}

#[test]
fn rmf_start_obi_events_require_both_the_argument_and_a_nonempty_packet() -> io::Result<()> {
    fn obi_events(talk: &TalkRuntime) -> Vec<u16> {
        talk.events()
            .iter()
            .filter_map(|event| match event {
                MessageEvent::ObiWindow { message } => Some(*message),
                _ => None,
            })
            .collect()
    }

    let bytes = packet_bytes(1, &[], &stream(&[&sentence(0, 1), &glyph(0x0041), &END]));
    let packet = MessagePacket::parse(0, &bytes, PageStyle::default(), TOKEN_LIMIT)?;

    let mut ordinary = TalkRuntime::default();
    assert!(ordinary.start(&packet));
    assert!(
        obi_events(&ordinary).is_empty(),
        "argument 4 does not carry RmfStart's bit-6 obi request"
    );

    let mut config = TalkConfig {
        raise_obi: true,
        ..TalkConfig::default()
    };
    config.sync = 1.0;
    let mut raised = TalkRuntime::new(config);
    assert!(raised.start(&packet));
    assert_eq!(obi_events(&raised), vec![5, 1, 0x0B]);

    let empty_bytes = packet_bytes(0, &[], &END);
    let empty = MessagePacket::parse(0, &empty_bytes, PageStyle::default(), TOKEN_LIMIT)?;
    let mut refused = TalkRuntime::new(config);
    assert!(!refused.start(&empty));
    assert!(
        obi_events(&refused).is_empty(),
        "FirstCodeProcess exits before the requested obi raise"
    );
    Ok(())
}

#[test]
fn name_window_raw_modes_and_null_speakers_follow_the_callback_bits() -> io::Result<()> {
    fn run_name(selector: u16, mode: u16, y: i16) -> io::Result<(TalkRuntime, NameWindow)> {
        let raw = packet_bytes(
            1,
            &[(280, 7)],
            &stream(&[
                &sentence(0, 1),
                &name_window(selector, mode, y, 9),
                &glyph(0x0041),
                &END,
            ]),
        );
        let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
        let mut talk = TalkRuntime::default();
        assert!(talk.start(&packet));
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        let request = talk
            .events()
            .iter()
            .find_map(|event| match event {
                MessageEvent::NameWindow(window) => Some(*window),
                _ => None,
            })
            .ok_or_else(|| invalid("name callback raised no event"))?;
        Ok((talk, request))
    }

    for (raw, source, anonymous, window) in [
        (0u16, NameSource::FrameOut, false, 6u8),
        (1, NameSource::Roster, false, 6),
        (2, NameSource::RmfPacket, false, 6),
        (3, NameSource::RmfPacket, false, 6),
        (5, NameSource::Roster, true, 6),
        (6, NameSource::RmfPacket, true, 6),
        (9, NameSource::Roster, false, 5),
    ] {
        let (talk, request) = run_name(1, raw, -56)?;
        assert_eq!(request.mode, raw, "lbu cmd[4] at 0x00317474");
        assert_eq!(request.source(), source, "andi cmd[4], 3 at 0x00317488");
        assert_eq!(
            request.anonymous(),
            anonymous,
            "bit 2 normalised at 0x003174B4-0x003174C4"
        );
        assert_eq!(
            request.window, window,
            "bit 3 selects window 5 at 0x00317484-90"
        );
        assert_eq!(request.y, -56, "cmd[6] stays signed");
        assert_eq!(request.speaker, Some(0));
        assert_eq!(
            talk.snapshot(2).name_window,
            (source != NameSource::FrameOut).then_some(request),
            "source zero frames out at 0x00317660-0x00317674"
        );
    }

    let (null, request) = run_name(0, 1, 64)?;
    assert_eq!(
        request.speaker, None,
        "GetCharaNo selector zero at 0x00315D10"
    );
    assert_eq!(null.snapshot(2).name_window, None);
    let (outside, request) = run_name(2, 2, 64)?;
    assert_eq!(request.speaker, None);
    assert_eq!(outside.snapshot(2).name_window, None);
    assert!(
        outside
            .diagnostics()
            .iter()
            .any(|entry| { entry.code() == "message.speaker.out_of_range" })
    );

    let (_, request) = run_name(1, 0xFF02, 64)?;
    assert_eq!(request.mode, 2);
    assert_eq!(request.source(), NameSource::RmfPacket);
    assert!(!request.anonymous());
    Ok(())
}

#[test]
fn roster_name_window_copies_the_speakers_live_personal_name_once() -> io::Result<()> {
    // SetTextCharaName2F5DB0 copies personal+0x2C from Disp; a later rename
    // (ForConeria's Cornelia/Rachel switch) waits for the next name command.
    let raw = packet_bytes(
        1,
        &[(45, 0)],
        &stream(&[
            &sentence(0, 1),
            &name_window(1, 1, 64, 9),
            &glyph(0x0041),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::default();
    assert!(talk.start(&packet));
    talk.set_proper_speaker_name(45, vec![0x71, 0x81, 0x83]);
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    let mut rachel = [0; 16];
    rachel[..3].copy_from_slice(&[0x71, 0x81, 0x83]);
    assert_eq!(
        talk.snapshot(2).name_window.and_then(|window| window.name),
        Some(rachel)
    );
    talk.set_proper_speaker_name(45, vec![0x62, 0x8f]);
    talk.step(&packet, &FixedPitch, PadInput::none())?;
    assert_eq!(
        talk.snapshot(3).name_window.and_then(|window| window.name),
        Some(rachel)
    );
    Ok(())
}

#[test]
fn name_window_y_is_signed_and_each_window_resolves_its_own_sentinel() {
    let mut window = NameWindow {
        mode: 1,
        window: 6,
        y: i16::MIN,
        message: 0,
        speaker: Some(0),
        name: None,
    };
    assert_eq!(window.resolved_y(), 92);
    window.window = 5;
    assert_eq!(window.resolved_y(), -208);
    for y in [-200, -56, -16, 24, 64, 79, 88, 96, 111, 118] {
        window.y = y;
        assert_eq!(
            window.resolved_y(),
            y,
            "authored localization y is preserved"
        );
    }
}

#[test]
fn same_rmf_name_packet_is_retained_and_a_missing_packet_clears() -> io::Result<()> {
    use lycoris_engine::world::talk::TalkState;
    use std::{collections::BTreeMap, sync::Arc};

    let dialogue: Arc<[u8]> = Arc::from(
        packet_bytes(
            1,
            &[(280, 0)],
            &stream(&[
                &sentence(0, 1),
                &name_window(1, 2, 64, 9),
                &glyph(0x0041),
                &END,
            ]),
        )
        .into_boxed_slice(),
    );
    let simple: Arc<[u8]> =
        Arc::from(packet_bytes(1, &[], &stream(&[&glyph(0x0042), &END])).into_boxed_slice());
    for present in [false, true] {
        let mut packets = BTreeMap::new();
        if present {
            packets.insert(9, Arc::clone(&simple));
        }
        let asset = MessageAsset {
            resource_bytes: None,
            packet: Arc::clone(&dialogue),
            simple_packets: Arc::new(packets),
            local_tiles: None,
            table_base: None,
        };
        let mut state = TalkState::default();
        assert!(state.start_asset(&talk_request(0), asset, 0, 1)?);
        state.step(1.0, 1, false)?;
        state.step(1.0, 2, false)?;
        assert_eq!(state.snapshot.name_window.is_some(), present);
        assert_eq!(state.name_packet().is_some(), present);
        assert_eq!(
            state
                .diagnostics
                .iter()
                .any(|entry| entry.code() == "message.name.packet_unresolved"),
            !present
        );
    }
    Ok(())
}

#[test]
fn rmf_speaker_resolution_preserves_default_and_current_character_variants() -> io::Result<()> {
    use lycoris_engine::world::talk::TalkState;
    use std::sync::Arc;

    let request = lycoris_engine::message::TalkRmfRequest {
        character: lycoris_engine::message::SpeakerEntry {
            character: 77,
            variant: 4,
        },
        ..talk_request(0)
    };
    let bytes: Arc<[u8]> = Arc::from(
        packet_bytes(1, &[(0, 9), (0x26AC, 7)], &stream(&[&sentence(0, 1), &END]))
            .into_boxed_slice(),
    );
    let mut state = TalkState::default();
    assert!(state.start(&request, bytes, 0, 3)?);
    assert_eq!(state.speakers[0], request.character);
    assert_eq!(state.speakers[1].character, 3);
    assert_eq!(state.speakers[1].variant, 7);
    assert_eq!(
        state.events.first(),
        Some(&MessageEvent::RmfSpeakerInitialised {
            entry: request.character,
        }),
        "RmfStart initialises the first resolved speaker before callbacks"
    );
    assert_eq!(
        state.events.get(1),
        Some(&MessageEvent::RmfSpeakerInitialised {
            entry: lycoris_engine::message::SpeakerEntry {
                character: 3,
                variant: 7,
            },
        }),
        "every resolved table row is initialised in table order"
    );
    assert!(
        matches!(
            state.events.get(2),
            Some(MessageEvent::WindowOpened { packet: 0, .. })
        ),
        "all speaker initialisation precedes the window and packet callbacks"
    );
    Ok(())
}

#[test]
fn a_provider_without_a_font_lays_every_glyph_at_the_null_arm() -> io::Result<()> {
    let run = placed_run(&mut NoFontProvider, three_glyph_packet())?;
    let reason = run
        .reason
        .ok_or_else(|| invalid("the default hook must state why it has no table"))?;
    assert!(
        reason.contains("disc file 26"),
        "the reason names the file LoadBasicFontData reads: {reason}"
    );
    let step = lycoris_formats::font::default_advance(Dimensions::DIALOGUE_2005.width) as i32;
    assert_eq!(step, 22, "(0x0B33 << 5) >> 12");
    assert_eq!(
        run.placed,
        vec![(0, step), (step, step), (step * 2, step)],
        "every advance is $fp, so the pen steps by a constant"
    );
    assert_eq!(run.width, step * 3);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE or LYCORIS_GAME_PATH"]
fn the_font_hook_lays_the_same_page_on_the_spacing_arm() -> io::Result<()> {
    let path = game_source()?;
    let source = lycoris_formats::source::open_source(
        Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    if !matches!(
        build,
        lycoris_core::GameBuild::Usa | lycoris_core::GameBuild::Debug
    ) {
        println!("skipped: the spacing arm is a 2005-build path; source is {build:?}");
        return Ok(());
    }
    let limits = lycoris_formats::font::Limits::default();
    let size = source.size(lycoris_formats::font::FONT_FILE)?;
    let bytes = source.read_range(lycoris_formats::font::FONT_FILE, 0, size)?;
    let font = lycoris_formats::font::Font::parse(&bytes, build, &limits)?;
    let words = [0x0041u16, 0x0053, 0x0060];
    let expected = words
        .iter()
        .map(|word| {
            lycoris_formats::font::glyph_page_slot(*word, 1).map(|slot| {
                font.advance(
                    Dimensions::DIALOGUE_2005.width,
                    slot.page,
                    slot.half,
                    slot.index,
                ) as i32
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| invalid("all three words are glyphs, not records"))?;
    let mut provider = FontProvider(std::sync::Arc::new(font));
    let run = placed_run(&mut provider, three_glyph_packet())?;
    assert!(run.reason.is_none(), "the provider answered a font");
    let mut pen = 0i32;
    for (index, advance) in expected.iter().enumerate() {
        assert_eq!(
            run.placed.get(index).copied(),
            Some((pen, *advance)),
            "glyph {index} is charged its own spacing byte"
        );
        pen += advance;
    }
    assert_eq!(run.width, pen);
    let fixed = lycoris_formats::font::default_advance(Dimensions::DIALOGUE_2005.width) as i32 * 3;
    assert!(
        run.width < fixed,
        "the disc's English face is narrower than three glyph boxes: {} vs {fixed}",
        run.width
    );
    assert!(
        expected.iter().any(|advance| *advance != expected[0]),
        "a spacing table that gave every glyph the same width would not be proportional"
    );
    source.validate_revision(&source.revision()?)?;
    Ok(())
}

#[test]
fn a_relative_dimension_record_scales_the_live_template() -> io::Result<()> {
    let mut relative = vec![0x03u8, 0x21];
    relative.extend_from_slice(&0x0800u16.to_le_bytes());
    relative.extend_from_slice(&0x0800u16.to_le_bytes());
    let stream = [
        sentence(0, 2),
        speed(0),
        glyph(0x0041),
        relative,
        glyph(0x0041),
        vec![0x00, 0x00],
    ]
    .concat();
    let run = placed_run(&mut NoFontProvider, packet_bytes(2, &[(1, 0)], &stream))?;
    let full = lycoris_formats::font::default_advance(Dimensions::DIALOGUE_2005.width) as i32;
    // 0x0B33 * 0x0800 >> 12 = 0x0599, and (0x0599 << 5) >> 12 = 11.
    let halved = lycoris_formats::font::default_advance(((0x0B33u32 * 0x0800) >> 12) as u16) as i32;
    assert_eq!((full, halved), (22, 11));
    assert_eq!(run.placed, vec![(0, full), (full, halved)]);
    Ok(())
}

/// USA RmfStart2EC1C8 refuses a live+B5 before changing its packet/speakers.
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
fn proper_uses_live_operands_and_places_substituted_glyphs() -> io::Result<()> {
    use lycoris_engine::message::talk::{ProperRequest, proper_request};
    let mut direct = vec![0x0f, 0x66, 0, 0, 7, 0];
    direct.extend_from_slice(&[0; 8]);
    let mut indirect = vec![0x0f, 0x66, 2, 1, 4, 0];
    indirect.extend_from_slice(&[0; 8]);
    let mut number = vec![0x0f, 0x66, 1, 3, 5, 0];
    number.extend_from_slice(&[0; 8]);
    let raw = packet_bytes(
        3,
        &[],
        &stream(&[
            &sentence(0, 3),
            &speed(0),
            &direct,
            &indirect,
            &number,
            &wait(1, 0),
            &END,
        ]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let proper = packet.proper_tokens()?;
    assert_eq!(proper.len(), 3);
    let mut values = [0u32; 256];
    values[4] = 27;
    values[5] = 123;
    assert_eq!(
        proper_request(&proper[0], &values),
        Some(ProperRequest::Character(7))
    );

    let mut indirect_character = direct.clone();
    indirect_character[3] = 1;
    indirect_character[4] = 4;
    let indirect_raw = packet_bytes(
        3,
        &[],
        &stream(&[&sentence(0, 3), &indirect_character, &END]),
    );
    let indirect_packet =
        MessagePacket::parse(0, &indirect_raw, PageStyle::default(), TOKEN_LIMIT)?;
    values[4] = 0x1_0002;
    assert_eq!(
        proper_request(&indirect_packet.proper_tokens()?[0], &values),
        Some(ProperRequest::Character(0x1_0002))
    );
    values[4] = 27;
    assert_eq!(
        proper_request(&proper[1], &values),
        Some(ProperRequest::Item(27))
    );
    assert_eq!(
        proper_request(&proper[2], &values),
        Some(ProperRequest::Number {
            value: 123,
            width: 3
        })
    );
    let mut talk = TalkRuntime::new(TalkConfig::default());
    talk.set_accuracy_boundary(true, 51);
    assert!(talk.start(&packet));
    talk.set_proper_words(proper[0].offset, vec![0x0060, 0x0061]);
    talk.set_proper_words(proper[1].offset, vec![0x0062]);
    talk.set_proper_words(proper[2].offset, vec![]);
    let mut restored = talk.clone();
    for _ in 0..5 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        restored.step(&packet, &FixedPitch, PadInput::none())?;
    }
    assert_eq!(talk.revealed(), 3);
    assert_eq!(talk.snapshot(5).total, 3);
    assert_eq!(talk.snapshot(5).revealed, restored.snapshot(5).revealed);
    assert_eq!(talk.snapshot(5).box_extent, restored.snapshot(5).box_extent);
    Ok(())
}

#[test]
fn numeric_proper_uses_the_attached_font_sjis_table() -> io::Result<()> {
    use lycoris_engine::message::talk::proper_number_words;
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .filter(|path| path.exists())
    else {
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let words = proper_number_words(&font, -42, 5)
        .ok_or_else(|| invalid("attached font could not map wide numeric glyphs"))?;
    assert_eq!(words.len(), 5);
    assert_eq!(&words[..2], &[1, 1], "wide spaces become the 01 built-in");
    let sjis: Vec<u16> = words[2..]
        .iter()
        .map(|word| font.shift_jis_code(*word).unwrap())
        .collect();
    assert_eq!(sjis, [0x7C81, 0x5382, 0x5182]);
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
    state.resume_jump(Some(request.target), 5, &mut NoVoiceSink)?;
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
fn strict_accuracy_refuses_proper_and_jump_before_their_fallbacks() -> io::Result<()> {
    for (subcode, finding) in [(0x66u8, "WG04"), (0x67u8, "WG05")] {
        let mut record = vec![0x0f, subcode];
        record.extend_from_slice(&[0; 12]);
        let raw = packet_bytes(0, &[], &stream(&[&sentence(0, 0), &record, &END]));
        let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
        let mut talk = TalkRuntime::new(TalkConfig::default());
        talk.set_accuracy_boundary(true, 42);
        assert!(talk.start(&packet));
        let mut error = None;
        for _ in 0..5 {
            match talk.step(&packet, &FixedPitch, PadInput::none()) {
                Ok(()) => {}
                Err(found) => {
                    error = Some(found);
                    break;
                }
            }
        }
        let error = error.expect("callback must be reached");
        assert!(error.to_string().contains(finding), "{error}");
        assert!(
            talk.window_open(),
            "the fallback must not close the message"
        );
    }
    Ok(())
}

#[test]
fn strict_accuracy_refuses_proper_noun_in_selection_option_before_open() -> io::Result<()> {
    let choice = vec![0x0f, 0x24, 0, 0, 2, 0];
    let mut proper = vec![0x0f, 0x66];
    proper.extend_from_slice(&[0; 12]);
    let first = stream(&[&proper, &END]);
    let second = stream(&[&glyph(0x0060), &END]);
    let raw = packet_bytes(
        0,
        &[],
        &stream(&[&sentence(0, 0), &choice, &first, &second]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let mut talk = TalkRuntime::new(TalkConfig::default());
    talk.set_accuracy_boundary(true, 43);
    assert!(talk.start(&packet));
    let mut error = None;
    for _ in 0..5 {
        match talk.step(&packet, &FixedPitch, PadInput::none()) {
            Ok(()) => {}
            Err(found) => {
                error = Some(found);
                break;
            }
        }
    }
    let error = error.expect("selection callback must be reached");
    assert!(error.to_string().contains("WG04"), "{error}");
    assert!(
        !talk.balloon.is_live(),
        "guard must precede balloon opening"
    );
    Ok(())
}

#[test]
fn selection_option_substitutes_resolved_proper_words_and_restores() -> io::Result<()> {
    let choice = vec![0x0f, 0x24, 0, 0, 2, 0];
    let mut proper = vec![0x0f, 0x66];
    proper.extend_from_slice(&[0; 12]);
    let first = stream(&[&proper, &END]);
    let second = stream(&[&glyph(0x0062), &END]);
    let raw = packet_bytes(
        0,
        &[],
        &stream(&[&sentence(0, 0), &choice, &first, &second]),
    );
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), TOKEN_LIMIT)?;
    let token = packet
        .proper_tokens()?
        .into_iter()
        .next()
        .expect("option Proper");
    let mut talk = TalkRuntime::new(TalkConfig::default());
    talk.set_accuracy_boundary(true, 44);
    assert!(talk.start(&packet));
    talk.set_proper_words(token.offset, vec![0x0060, 0x0061]);
    for _ in 0..5 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        if talk.balloon.is_live() {
            break;
        }
    }
    assert!(talk.balloon.is_live());
    let words: Vec<u16> = talk.balloon_options()[0]
        .lines
        .iter()
        .flat_map(|line| line.glyphs.iter().map(|glyph| glyph.word))
        .collect();
    assert_eq!(words, [0x0060, 0x0061]);
    let restored = talk.clone();
    assert_eq!(
        talk.snapshot(44).balloon_options,
        restored.snapshot(44).balloon_options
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
