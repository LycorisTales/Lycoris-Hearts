//! Event scripts as text: the whole-script `.evds` form and `messages.txt`,
//! on a synthetic script, message container and inner Kods.
use lycoris_core::GameBuild;
use lycoris_formats::{
    evd_writer::{Place, Program, assemble_program, disassemble},
    event_text::{EventText, export_event, import_event, import_messages},
    kods::{Kods, KodsTable},
    message_text::{GlyphCodec, decode_packet, encode_packet},
    rmf::{MISSING_PACKET, TableBase},
    rmf_writer::{Layout, table_base_for},
};
use std::io;

const BUILD: GameBuild = GameBuild::Usa;

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// A script with every shape the text has to keep: a message, a jump with
/// the keep-going bit clear, a one-word conditional jump into the middle of
/// a command, an op with argument and flags bytes, a 0xF1 whose count byte
/// is not zero, a jump with no words, a plain jump back, an end, bytes no
/// command covers, a marker table with a pad and an entry between commands,
/// and bytes after the table.
fn script() -> Vec<u8> {
    let mut data = b"EVD\x01".to_vec();
    data.extend(words(&[7, 0]));
    // +12 message 2.
    data.extend(words(&[0x8004_0189, 2]));
    // +20 jump, keep-going clear: base 28, target 36 -> +2 words.
    data.extend(words(&[0x0000_0102, 2]));
    // +28 one-word conditional jump: base 44, target 40 (inside +36) -> -1.
    data.extend(words(&[
        0x8000_0102,
        0x0300_0000 | (-1i32 as u32 & 0x00ff_ffff),
    ]));
    // +36 op 0x14, argument 1, flags 0x40.
    data.extend(words(&[0x4001_0214, 0x10, 0x20]));
    // +48 a 0xF1 with a count byte of 3.
    data.extend(words(&[0x8003_07f1]));
    // +52 a jump with no words.
    data.extend(words(&[0x8000_0002]));
    // +56 jump back to +12: base 64 -> -13 words.
    data.extend(words(&[0x8000_0102, -13i32 as u32 & 0x00ff_ffff]));
    // +64 end.
    data.extend(words(&[0x0000_00ff]));
    // +68 a header claiming more words than remain: uncovered bytes.
    data.extend(words(&[0x8000_0510, 0xdead_beef]));
    // +76 marker table: pad 0x1234, entries +12, +40 and +64.
    let table = data.len() as u32 / 4;
    data[8..12].copy_from_slice(&table.to_le_bytes());
    data.extend(words(&[3 | (0x1234 << 16), 12 / 4, 40 / 4, 64 / 4]));
    data.extend(words(&[0xcafe_f00d]));
    data
}

const SCRIPT_TEXT: &str = "\
flags 0x7
@m0:
    message 2
    word 0x00000102 0x00000000 jump @c3
    word 0x80000102 0x03000000 jump @byte:0x28
@c3:
    op 0x14 arg=0x01 flags=0x40 0x10 0x20
    word 0x800307f1
    word 0x80000002
    jump @m0
@m2:
    word 0x000000ff
region_tail 10050080efbeadde
markers pad=0x1234 ; 3 entries
marker @m0
marker @byte:0x28
marker @m2
tail 0df0feca
";

/// Letters and a little punctuation on words 0x20 and up; `#` is 0x54.
fn codec() -> GlyphCodec {
    GlyphCodec::from_entries(
        "test",
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#!.,?"
            .chars()
            .zip(0x20u16..)
            .map(|(character, word)| (word, character)),
    )
}

/// An RMF1 container in the 0x18 layout: `slots` index into `packets`
/// (`None` absent), then a glyph block and spacing bytes.
fn container(slots: &[Option<usize>], packets: &[Vec<u8>]) -> Vec<u8> {
    let block = [7u8; 512];
    let spacing = [3u8, 0, 0, 0];
    let table_end = TableBase::English.offset() + slots.len() * 4;
    let mut starts = Vec::new();
    let mut at = table_end;
    for packet in packets {
        starts.push(at);
        at += packet.len();
    }
    let area_end = at;
    let mut out = b"RMF1".to_vec();
    out.extend_from_slice(&206u32.to_le_bytes());
    out.extend_from_slice(&(block.len() as u32).to_le_bytes());
    out.extend_from_slice(&(area_end as u32).to_le_bytes());
    out.extend_from_slice(&(slots.len() as u32).to_le_bytes());
    out.extend_from_slice(&((area_end + block.len()) as u32).to_le_bytes());
    for slot in slots {
        let offset = slot.map_or(MISSING_PACKET, |index| starts[index] as u32);
        out.extend_from_slice(&offset.to_le_bytes());
    }
    for packet in packets {
        out.extend_from_slice(packet);
    }
    out.extend_from_slice(&block);
    out.extend_from_slice(&spacing);
    out
}

const HELLO: &str = "{speakers:280.0}{page}Hello there.\nHow are you?";
const OK: &str = "{speakers}{page}OK!";

/// Slots 0 and 3 share the first packet; slot 1 is absent.
fn messages() -> io::Result<Vec<u8>> {
    let codec = codec();
    Ok(container(
        &[Some(0), None, Some(1), Some(0)],
        &[encode_packet(HELLO, &codec)?, encode_packet(OK, &codec)?],
    ))
}

const OTHER: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

/// An inner Kods holding `members` back to back.
fn inner(members: &[&[u8]]) -> io::Result<Vec<u8>> {
    let mut first = Vec::new();
    let mut at = 0u32;
    for member in members {
        first.push(at);
        at += member.len() as u32;
    }
    let mut out = KodsTable {
        flags: 0,
        first,
        second: None,
    }
    .to_bytes()?;
    for member in members {
        out.extend_from_slice(member);
    }
    Ok(out)
}

fn event() -> io::Result<Vec<u8>> {
    inner(&[&script(), &messages()?, &OTHER])
}

fn member(inner: &[u8], slot: usize) -> io::Result<Vec<u8>> {
    let slice = Kods::parse(inner, 0)?
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == slot)
        .ok_or_else(|| io::Error::other("no such member"))?;
    Ok(inner[slice.offset..slice.offset + slice.bytes].to_vec())
}

/// The packet in `slot` of a container, decoded.
fn message(container: &[u8], slot: usize) -> io::Result<Option<String>> {
    let layout = Layout::parse(container, table_base_for(container, BUILD)?)?;
    layout
        .packet(container, slot)
        .map(|bytes| decode_packet(bytes, &codec()))
        .transpose()
}

#[test]
fn a_whole_script_reads_as_text_and_assembles_to_the_same_bytes() -> io::Result<()> {
    let data = script();
    let program = Program::decode(&data)?;
    let text = disassemble(&program);
    assert!(text.starts_with("; "), "a comment line first");
    let body: String = text
        .lines()
        .skip(1)
        .map(|line| format!("{line}\n"))
        .collect();
    assert_eq!(body, SCRIPT_TEXT);
    let again = assemble_program(&text)?;
    assert_eq!(again, program, "jump distances are worked out on assembly");
    assert_eq!(again.encode()?, data);
    Ok(())
}

#[test]
fn whole_script_places_name_commands_markers_and_bytes() -> io::Result<()> {
    let program = assemble_program(
        "flags 3 ; header flags\n\
         @top:\n\
         op 0x10 0x10000\n\
         jump @last\n\
         if 5 7 0 jump @top\n\
         jump @marker:1\n\
         jump @command:0\n\
         @last:\n\
         op 0xff\n\
         markers @top @end\n\
         marker @byte:0x10\n",
    )?;
    assert_eq!(program.flags, 3);
    let targets: Vec<Option<Place>> = program
        .commands
        .iter()
        .map(|command| command.target)
        .collect();
    assert_eq!(
        targets,
        [
            None,
            Some(Place::Command(5)),
            Some(Place::Command(0)),
            Some(Place::Command(5)),
            Some(Place::Command(0)),
            None,
        ]
    );
    let markers = program.markers.as_ref().expect("a marker table");
    assert_eq!(markers.pad, 0);
    assert_eq!(
        markers.entries,
        [Place::Command(0), Place::Command(5), Place::Offset(16)]
    );
    assert_eq!(program.commands[5].header, 0x8000_00ff);
    assert_eq!(Program::decode(&program.encode()?)?, program);
    Ok(())
}

#[test]
fn whole_script_mistakes_are_refused() {
    for bad in [
        "op 0x10\n",
        "flags 0\nflags 1\n",
        "flags 0\njump @nowhere\n",
        "flags 0\n@a:\n",
        "flags 0\n@start:\nop 0x10\n",
        "flags 0\nop 0x10\nmarker @start\n",
        "flags 0\nop 0x10\ntail 00000000\n",
        "flags 0\nop 0x10\nregion_tail 000000\n",
        "flags 0\nregion_tail zz\n",
        "flags 0\nmarkers\nop 0x10\n",
        "flags 0\nop 0x10\nmarkers @marker:0\n",
        "flags 0\nword 0x80000102 0x0\n",
        "flags 0\nword 0x80000002 jump @start\n",
        "flags 0\nword 0x80000110 0x1 jump @start\n",
        "flags 0\nop 0xf0 1\n",
        "flags 0\nop 0x02 0\n",
        "flags 0\nmessage @hello\n",
        "flags 0\njump @command:3\nop 0x10\n",
        "flags 0\nfrobnicate\n",
    ] {
        assert!(assemble_program(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn an_unedited_export_imports_to_the_same_bytes() -> io::Result<()> {
    let codec = codec();
    let event = event()?;
    let text = export_event(&event, &codec, BUILD)?;
    assert_eq!(text.script, disassemble(&Program::decode(&script())?));
    let blocks =
        format!("### 0\n{HELLO}\n### 1 absent\n### 2\n{OK}\n### 3 ; same packet as 0\n{HELLO}\n");
    assert!(
        text.messages.ends_with(&blocks),
        "messages.txt:\n{}",
        text.messages
    );
    assert_eq!(import_event(&event, &text, &codec, BUILD)?, event);
    // Windows line endings and blank lines between blocks change nothing.
    let loose = EventText {
        script: text.script.replace('\n', "\r\n"),
        messages: text.messages.replace("###", "\n###").replace('\n', "\r\n"),
    };
    assert_eq!(import_event(&event, &loose, &codec, BUILD)?, event);
    Ok(())
}

#[test]
fn a_changed_message_replaces_its_packet_alone() -> io::Result<()> {
    let codec = codec();
    let event = event()?;
    let text = export_event(&event, &codec, BUILD)?;
    let edited = EventText {
        script: text.script.clone(),
        messages: text.messages.replace(OK, "{speakers}{page}Bye now."),
    };
    let new = import_event(&event, &edited, &codec, BUILD)?;
    assert_eq!(member(&new, 0)?, script());
    assert_eq!(member(&new, 2)?, OTHER);
    let (old, rebuilt) = (messages()?, member(&new, 1)?);
    assert_eq!(
        message(&rebuilt, 2)?.as_deref(),
        Some("{speakers}{page}Bye now.")
    );
    for slot in 0..4 {
        if slot != 2 {
            assert_eq!(message(&rebuilt, slot)?, message(&old, slot)?);
        }
    }
    assert_eq!(export_event(&new, &codec, BUILD)?.messages, edited.messages);

    // Editing one slot of a shared packet gives that slot its own.
    let at = text.messages.find("### 3").expect("block 3");
    let (head, rest) = text.messages.split_at(at);
    let edited = EventText {
        script: text.script.clone(),
        messages: format!("{head}{}", rest.replace("How are you?", "Fine?")),
    };
    let rebuilt = member(&import_event(&event, &edited, &codec, BUILD)?, 1)?;
    assert_eq!(message(&rebuilt, 0)?.as_deref(), Some(HELLO));
    assert_eq!(
        message(&rebuilt, 3)?.as_deref(),
        Some("{speakers:280.0}{page}Hello there.\nFine?")
    );
    Ok(())
}

#[test]
fn blocks_past_the_last_add_messages_and_absent_slots_can_be_filled() -> io::Result<()> {
    let codec = codec();
    let event = event()?;
    let text = export_event(&event, &codec, BUILD)?;
    let edited = EventText {
        script: text.script.clone(),
        messages: format!(
            "{}\n### 4\n{{speakers}}New!\n\n### 5\n{{speakers}}{{page}}Again.\n",
            text.messages
                .replace("### 1 absent", "### 1\n{speakers}Now here.")
        ),
    };
    let rebuilt = member(&import_event(&event, &edited, &codec, BUILD)?, 1)?;
    let layout = Layout::parse(&rebuilt, table_base_for(&rebuilt, BUILD)?)?;
    assert_eq!(layout.count, 6);
    assert_eq!(
        message(&rebuilt, 1)?.as_deref(),
        Some("{speakers}Now here.")
    );
    assert_eq!(message(&rebuilt, 4)?.as_deref(), Some("{speakers}New!"));
    assert_eq!(
        message(&rebuilt, 5)?.as_deref(),
        Some("{speakers}{page}Again.")
    );
    for slot in [0, 2, 3] {
        assert_eq!(message(&rebuilt, slot)?, message(&messages()?, slot)?);
    }
    Ok(())
}

#[test]
fn trailing_line_breaks_and_header_like_lines_survive_the_text() -> io::Result<()> {
    let codec = codec();
    let packet = encode_packet("{speakers}A\n### B\n", &codec)?;
    let event = inner(&[&script(), &container(&[Some(0)], &[packet])])?;
    let text = export_event(&event, &codec, BUILD)?;
    assert!(
        text.messages
            .ends_with("### 0\n{speakers}A\n{glyph:0054}## B{raw:0a00}\n"),
        "messages.txt:\n{}",
        text.messages
    );
    assert_eq!(import_event(&event, &text, &codec, BUILD)?, event);
    Ok(())
}

#[test]
fn messages_txt_mistakes_are_refused() -> io::Result<()> {
    let codec = codec();
    let rmf = messages()?;
    let good = format!("### 0\n{HELLO}\n### 1 absent\n### 2\n{OK}\n### 3\n{HELLO}\n");
    assert_eq!(import_messages(&rmf, &good, &codec, BUILD)?, rmf);
    for bad in [
        good.replace("### 2", "### 4"),
        good.replace("### 1 absent", "### 1 absent\n{speakers}X"),
        good.replace(&format!("### 2\n{OK}"), "### 2 absent"),
        good.replace(&format!("### 3\n{HELLO}\n"), ""),
        format!("{good}### 4 absent\n"),
        good.replace(OK, ""),
        good.replace(OK, "{speakers}{nope}"),
        format!("hello\n{good}"),
        good.replace("### 2", "### two"),
    ] {
        assert!(
            import_messages(&rmf, &bad, &codec, BUILD).is_err(),
            "{bad:?}"
        );
    }
    Ok(())
}

#[test]
fn a_script_without_messages_exports_none_and_takes_none() -> io::Result<()> {
    let codec = codec();
    for event in [inner(&[&script()])?, inner(&[&script(), &[]])?] {
        let text = export_event(&event, &codec, BUILD)?;
        assert_eq!(text.messages, "");
        assert_eq!(import_event(&event, &text, &codec, BUILD)?, event);
        let with_messages = EventText {
            script: text.script.clone(),
            messages: "### 0\n{speakers}A\n".into(),
        };
        assert!(import_event(&event, &with_messages, &codec, BUILD).is_err());
    }
    Ok(())
}

#[test]
fn a_changed_script_is_rebuilt_and_the_other_members_kept() -> io::Result<()> {
    let codec = codec();
    let event = event()?;
    let text = export_event(&event, &codec, BUILD)?;
    let edited = EventText {
        script: text
            .script
            .replacen("flags 0x7\n", "flags 0x7\n    op 0x10 0x1\n", 1),
        messages: text.messages.clone(),
    };
    let new = import_event(&event, &edited, &codec, BUILD)?;
    let program = Program::decode(&member(&new, 0)?)?;
    let original = Program::decode(&script())?;
    assert_eq!(program.commands.len(), original.commands.len() + 1);
    assert_eq!(program.commands[0].header, 0x8000_0110);
    assert_eq!(program.marker_command(0), Some(1));
    assert_eq!(program.marker_command(2), Some(8));
    assert_eq!(program.commands[7].target, Some(Place::Command(1)));
    assert_eq!(program.region_tail, original.region_tail);
    assert_eq!(program.tail, original.tail);
    assert_eq!(member(&new, 1)?, messages()?);
    assert_eq!(member(&new, 2)?, OTHER);
    Ok(())
}
