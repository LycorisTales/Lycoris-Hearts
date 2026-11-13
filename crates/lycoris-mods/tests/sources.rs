//! Mod sources: event scripts, message texts and `items.toml` compiled
//! to disc bytes, on synthetic data (the disc checks are separate).
use lycoris_core::GameBuild;
use lycoris_formats::{
    evd_writer::{Place, Program},
    event_text::export_messages,
    item_names::{self, NameText},
    item_parameters::RECORD_BYTES,
    message_text::{GlyphCodec, decode_packet, encode_packet},
    rmf::{MISSING_PACKET, TableBase},
    rmf_writer::{Layout, table_base_for},
};
use lycoris_mods::sources::{
    SourceKind, apply_item_names, apply_item_records, changed_items, compile_messages,
    compile_script, export_items, kind_of, parse_items,
};
use std::io;

const BUILD: GameBuild = GameBuild::Usa;

fn error_text<T>(result: io::Result<T>) -> String {
    match result {
        Ok(_) => String::new(),
        Err(error) => error.to_string(),
    }
}

#[test]
fn file_names_pick_the_source_kind() {
    assert_eq!(
        kind_of("events/500/19/script.evds"),
        Some(SourceKind::Script)
    );
    assert_eq!(
        kind_of("events\\500\\19\\messages.txt"),
        Some(SourceKind::Messages)
    );
    assert_eq!(kind_of("messages/204-60.TXT"), Some(SourceKind::Messages));
    assert_eq!(kind_of("items.toml"), Some(SourceKind::Items));
    assert_eq!(kind_of("data/Weapons.Items.toml"), Some(SourceKind::Items));
    assert_eq!(kind_of("mod.toml"), None);
    assert_eq!(kind_of("pieces/1207-0-45.bin"), None);
    assert_eq!(kind_of("events/500/19/original.bin"), None);
}

// ----------------------------------------------------------------- script --

const SCRIPT: &str = "\
; A test script.
flags 0x3
@top:
    message 2
    if 0x05 0x10 0x0 jump @done
    jump @top
@done:
    op 0xff
";

#[test]
fn a_script_compiles_to_evd_bytes() -> io::Result<()> {
    let bytes = compile_script(SCRIPT)?;
    assert_eq!(bytes.get(..4), Some(&b"EVD\x01"[..]));
    let program = Program::decode(&bytes)?;
    assert_eq!(program.flags, 3);
    assert_eq!(program.markers, None);
    let targets: Vec<Option<Place>> = program
        .commands
        .iter()
        .map(|command| command.target)
        .collect();
    assert_eq!(
        targets,
        [None, Some(Place::Command(3)), Some(Place::Command(0)), None]
    );
    assert_eq!(program.commands[0].operands, [2]);
    assert_eq!(program.commands[3].header, 0x8000_00ff);
    // A byte-order mark and Windows line ends change nothing.
    let windows = format!("\u{feff}{}", SCRIPT.replace('\n', "\r\n"));
    assert_eq!(compile_script(&windows)?, bytes);
    Ok(())
}

#[test]
fn script_mistakes_name_the_line() {
    let error = error_text(compile_script("flags 0\nop 0x10\nfrobnicate\n"));
    assert!(error.contains("line 3"), "{error}");
    assert!(compile_script("flags 0\njump @nowhere\n").is_err());
    assert!(compile_script("op 0x10\n").is_err(), "flags is required");
}

// --------------------------------------------------------------- messages --

/// Letters and a little punctuation on words 0x20 and up.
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
/// (`None` absent), then a file-local glyph block and spacing bytes.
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

/// The packet in `slot` of a container, decoded.
fn message(container: &[u8], slot: usize) -> io::Result<Option<String>> {
    let layout = Layout::parse(container, table_base_for(container, BUILD)?)?;
    layout
        .packet(container, slot)
        .map(|bytes| decode_packet(bytes, &codec()))
        .transpose()
}

#[test]
fn messages_apply_onto_the_disc_container() -> io::Result<()> {
    let codec = codec();
    let original = container(
        &[Some(0), None, Some(1)],
        &[encode_packet(HELLO, &codec)?, encode_packet(OK, &codec)?],
    );
    let text = export_messages(&original, &codec, BUILD)?;
    // Unedited, the container comes back as it is.
    assert_eq!(compile_messages(&original, &text, &codec, BUILD)?, original);
    let edited = text.replace(OK, "{speakers}{page}Bye now.");
    let rebuilt = compile_messages(&original, &edited, &codec, BUILD)?;
    assert_eq!(message(&rebuilt, 0)?.as_deref(), Some(HELLO));
    assert_eq!(message(&rebuilt, 1)?, None);
    assert_eq!(
        message(&rebuilt, 2)?.as_deref(),
        Some("{speakers}{page}Bye now.")
    );
    // The glyph block and its spacing bytes move with the packets.
    assert!(rebuilt.ends_with(&[3, 0, 0, 0]));
    // A block past the last adds a message.
    let added = compile_messages(
        &original,
        &format!("{edited}### 3\n{{speakers}}New!\n"),
        &codec,
        BUILD,
    )?;
    assert_eq!(message(&added, 3)?.as_deref(), Some("{speakers}New!"));
    // A byte-order mark and Windows line ends change nothing.
    let windows = format!("\u{feff}{}", edited.replace('\n', "\r\n"));
    assert_eq!(
        compile_messages(&original, &windows, &codec, BUILD)?,
        rebuilt
    );
    Ok(())
}

#[test]
fn message_mistakes_are_refused() -> io::Result<()> {
    let codec = codec();
    let original = container(&[Some(0)], &[encode_packet(OK, &codec)?]);
    // Not a message container.
    let error = error_text(compile_messages(
        b"Kods\0\0\0\0",
        "### 0\n{speakers}A\n",
        &codec,
        BUILD,
    ));
    assert!(error.contains("RMF1"), "{error}");
    // A character the codec has no glyph for, and a block out of order.
    assert!(compile_messages(&original, "### 0\n{speakers}\u{2603}\n", &codec, BUILD).is_err());
    assert!(compile_messages(&original, "### 1\n{speakers}A\n", &codec, BUILD).is_err());
    Ok(())
}

// ------------------------------------------------------------------ items --

fn record_mut(table: &mut [u8], item: usize) -> &mut [u8] {
    &mut table[item * RECORD_BYTES..(item + 1) * RECORD_BYTES]
}

fn put(record: &mut [u8], at: usize, bytes: &[u8]) {
    record[at..at + bytes.len()].copy_from_slice(bytes);
}

/// Eight records, one per layout plus bits no field names.
fn item_table() -> Vec<u8> {
    let mut table = vec![0u8; RECORD_BYTES * 8];
    // 1: a weapon (fire, capacity 9, class 2, attack 150, long reach, attach
    // 1) with unknown bits in byte 0x14 and bit 25 of the last word.
    let weapon = record_mut(&mut table, 1);
    put(weapon, 0x00, &3186u16.to_le_bytes());
    put(weapon, 0x02, &491u16.to_le_bytes());
    put(weapon, 0x04, &7u16.to_le_bytes());
    put(weapon, 0x06, &0x5008u16.to_le_bytes());
    put(weapon, 0x08, &0x3f80_0000u32.to_le_bytes());
    put(weapon, 0x0c, &1500u32.to_le_bytes());
    put(weapon, 0x10, &750u32.to_le_bytes());
    put(weapon, 0x14, &[0x1d, 0x80, 0x1d, 0x00]);
    let word = 3 | 9 << 3 | 2 << 7 | 150 << 11 | 2 << 19 | 1 << 25 | 1 << 30;
    put(weapon, 0x18, &u32::to_le_bytes(word));
    // 2: armour (paralyze 25 %, poison 100 %, water, defence 40, bit 31).
    let armour = record_mut(&mut table, 2);
    put(armour, 0x14, &[0x20, 0x00, 0x18, 0x00]);
    let word = 1 | 3 << 10 | 2 << 20 | 40 << 23 | 1 << 31;
    put(armour, 0x18, &u32::to_le_bytes(word));
    // 3: an accessory with every ailment at 100 % and bit 24.
    let accessory = record_mut(&mut table, 3);
    put(accessory, 0x14, &[0x34, 0x80, 0x1d, 0x00]);
    put(accessory, 0x18, &u32::to_le_bytes(0x000f_ffff | 1 << 24));
    // 4: a record (music 124) with a high half no field names.
    let music = record_mut(&mut table, 4);
    put(music, 0x14, &[0x50, 0x80, 0x07, 0x00]);
    put(music, 0x18, &u32::to_le_bytes(124 | 0x1234 << 16));
    // 5: a tactics book (tactic 0x17).
    let book = record_mut(&mut table, 5);
    put(book, 0x14, &[0x6c, 0xca, 0x07, 0x00]);
    put(book, 0x18, &u32::to_le_bytes(0x0517));
    // 6: a consumable with a whole last word and byte 0x17 set.
    let consumable = record_mut(&mut table, 6);
    put(consumable, 0x08, &16u32.to_le_bytes());
    put(consumable, 0x14, &[0x70, 0xd6, 0x07, 0x5a]);
    put(consumable, 0x18, &u32::to_le_bytes(0x1234_5678));
    // 7: every bit set (kind 15).
    record_mut(&mut table, 7).fill(0xff);
    table
}

/// Names for the same eight items (English records).
fn name_table(codec: &GlyphCodec) -> io::Result<Vec<u8>> {
    let mut table = vec![0u8; 42 * 8];
    let names = [
        (1, "Flame Sword", Vec::new()),
        (2, "Mail (II)", Vec::new()),
        (3, "Ring", vec![0xaa, 0x00, 0xbb]),
        (5, "ABCDEFGHIJKLMNOPQRSTU", Vec::new()),
    ];
    for (item, name, tail) in names {
        let name = NameText {
            name: name.to_owned(),
            tail,
        };
        item_names::write_name(&mut table, item, &name, codec, BUILD)?;
    }
    // 4: H, a word with no character, a.
    put(
        &mut table[4 * 42..],
        0,
        &[0x6a, 0x00, 0x03, 0x00, 0x7d, 0x00],
    );
    Ok(table)
}

#[test]
fn exported_items_parse_back_to_the_same_tables() -> io::Result<()> {
    let codec = GlyphCodec::english()?;
    let records = item_table();
    let names = name_table(&codec)?;
    let numbers: Vec<u32> = (0..8).collect();
    let text = export_items(&records, &names, &numbers, &codec, BUILD)?;
    for line in [
        "number = 1\nname = \"Flame Sword\"\nkind = 1 # weapon\n",
        "special_effect = 0x5008\n",
        "effect_parameter = 0x3f800000\n",
        "element = \"fire\"\ncapacity = 9\nclass = 2\nattack = 150\nreach = \"long\"\nattach = 1\n",
        "raw = \"00000000 00000000 00000000 00000000 00000000 0d000000 00000002\"\n",
        "evasion = { paralyze = 25, poison = 100 }\ndefence_element = \"water\"\ndefence = 40\n",
        "kind = 5 # record\n",
        "music = 124\n",
        "tactic = 23\n",
        "value = 0x12345678\n",
        "name = \"Ring\"\nname_tail = \"aa00bb\"\n",
        "name = \"H{glyph:0003}a\"\n",
        "number = 0\nname = \"\"\nkind = 0\n",
    ] {
        assert!(text.contains(line), "{line:?} in:\n{text}");
    }
    let items = parse_items(&text)?;
    assert_eq!(items.numbers().collect::<Vec<_>>(), numbers);
    assert!(items.has_names());
    assert_eq!(
        apply_item_records(&vec![0u8; records.len()], &items)?,
        records
    );
    assert_eq!(
        apply_item_names(&vec![0u8; names.len()], &items, &codec, BUILD)?,
        names
    );
    // A subset in another order changes only those items.
    let some = parse_items(&export_items(&records, &names, &[6, 2], &codec, BUILD)?)?;
    let mut expected = vec![0u8; records.len()];
    for item in [2, 6] {
        let range = item * RECORD_BYTES..(item + 1) * RECORD_BYTES;
        expected[range.clone()].copy_from_slice(&records[range]);
    }
    assert_eq!(
        apply_item_records(&vec![0u8; records.len()], &some)?,
        expected
    );
    Ok(())
}

#[test]
fn changed_items_are_those_whose_record_or_name_differs() -> io::Result<()> {
    let codec = GlyphCodec::english()?;
    let records = item_table();
    let names = name_table(&codec)?;
    assert!(changed_items(&records, &names, &records, &names, BUILD).is_empty());
    let mut changed_records = records.clone();
    changed_records[3 * RECORD_BYTES + 0x0c] = 1;
    // A table cut short mid-record (as a modded disc's can be) changes
    // nothing past its last whole record.
    changed_records.truncate(changed_records.len() - 16);
    let mut changed_names = names.clone();
    changed_names[5 * 42] = 0x64;
    assert_eq!(
        changed_items(&records, &names, &changed_records, &changed_names, BUILD),
        [3, 5]
    );
    Ok(())
}

const NEW_ITEMS: &str = r#"
# A new weapon and armour, written by hand.
[[item]]
number = 2
name = "Test Blade"
kind = 1
model = 3040
picture = 518
equippable = true
sellable = 1
special_effect = 0x5009
element = "Wind"
capacity = 15
attack = 200
reach = 0

[[item]]
number = 3
kind = 2
defence = 5
evasion = { poison = 50, death = 100 }

[[item]]
number = 4
kind = 3
raw = "00000000 00000000 00000000 00000000 00000000 00000000 00000000"
[item.evasion]
blind = 25
"#;

#[test]
fn hand_written_items_set_their_fields() -> io::Result<()> {
    let codec = GlyphCodec::english()?;
    let items = parse_items(NEW_ITEMS)?;
    assert_eq!(items.len(), 3);
    let blade = items
        .get(2)
        .ok_or_else(|| io::Error::other("item 2 parsed"))?;
    assert_eq!(blade.line, Some(4));
    let record = &blade.record;
    assert_eq!(record[0..4], [0xe0, 0x0b, 0x06, 0x02]);
    assert_eq!(record[6..8], [0x09, 0x50]);
    assert_eq!(record[0x14..0x18], [0x10, 0x00, 0x09, 0x00]);
    let word = 4u32 | 15 << 3 | 200 << 11;
    assert_eq!(record[0x18..0x1c], word.to_le_bytes());
    let armour = items
        .get(3)
        .ok_or_else(|| io::Error::other("item 3 parsed"))?;
    assert_eq!(armour.name, None);
    let word = 2u32 << 10 | 3 << 18 | 5 << 23;
    assert_eq!(armour.record[0x18..0x1c], word.to_le_bytes());
    let accessory = items
        .get(4)
        .ok_or_else(|| io::Error::other("item 4 parsed"))?;
    assert_eq!(accessory.record[0x14], 0x30);
    assert_eq!(accessory.record[0x18..0x1c], (1u32 << 14).to_le_bytes());

    // Names go to table 24; items without one keep theirs.
    let names = name_table(&codec)?;
    let renamed = apply_item_names(&names, &items, &codec, BUILD)?;
    assert_eq!(
        item_names::read_name(&renamed, 2, &codec, BUILD)?.name,
        "Test Blade"
    );
    assert_eq!(renamed[3 * 42..4 * 42], names[3 * 42..4 * 42]);
    assert_eq!(renamed[4 * 42..5 * 42], names[4 * 42..5 * 42]);

    // The inline spelling and an empty file.
    let inline = parse_items("item = [{ number = 1, kind = 5, music = 3 }]\n")?;
    assert_eq!(inline.items[0].record[0x18..0x1a], [3, 0]);
    assert!(parse_items("# nothing yet\n")?.is_empty());
    Ok(())
}

#[test]
fn items_toml_mistakes_name_the_item_key_and_line() {
    let cases: [(&str, &[&str]); 18] = [
        (
            "[[item]]\nnumber = 1\natack = 5\n",
            &["line 3", "item 1", "`atack`", "not an item key"],
        ),
        (
            "[[item]]\nnumber = 1\nkind = 2\nattack = 5\n",
            &["line 4", "`attack`", "weapons (kind 1)", "kind 2"],
        ),
        (
            "[[item]]\nnumber = 1\nkind = 1\nelement = \"lava\"\n",
            &["line 4", "`element`", "lava"],
        ),
        (
            "[[item]]\nnumber = 1\nkind = 1\nattack = 256\n",
            &["`attack`", "0 to 255"],
        ),
        ("[[item]]\nnumber = 1\nkind = 16\n", &["`kind`", "0 to 15"]),
        (
            "[[item]]\nnumber = 1\nequippable = \"yes\"\n",
            &["`equippable`", "true or false"],
        ),
        (
            "[[item]]\nnumber = 1\nkind = 2\nevasion = { sleep = 100 }\n",
            &["`evasion`", "sleep"],
        ),
        (
            "[[item]]\nnumber = 1\nkind = 2\nevasion = { poison = 30 }\n",
            &["`evasion`", "0, 25, 50 or 100"],
        ),
        (
            "[[item]]\nnumber = 1\nraw = \"0011\"\n",
            &["`raw`", "2 bytes"],
        ),
        (
            "[[item]]\nnumber = 1\nraw = \"zz\"\n",
            &["`raw`", "not hex"],
        ),
        (
            "[[item]]\nnumber = 1\nname_tail = \"00\"\n",
            &["`name_tail`", "needs a `name`"],
        ),
        ("[[item]]\nnumber = 1\nname = 5\n", &["`name`", "string"]),
        ("[[item]]\nkind = 1\n", &["no `number`"]),
        ("[[item]]\nnumber = -1\n", &["line 2", "`number`"]),
        (
            "[[item]]\nnumber = 1\n\n[[item]]\nnumber = 1\n",
            &["line 5", "item 1 is listed twice", "line 2"],
        ),
        ("[[item]\nnumber = 1\n", &["not valid TOML at line 1"]),
        ("version = 1\n", &["line 1", "`version`"]),
        ("item = 5\n", &["`item`"]),
    ];
    for (text, parts) in cases {
        let error = error_text(parse_items(text));
        assert!(!error.is_empty(), "{text:?} was accepted");
        for part in parts {
            assert!(error.contains(part), "{text:?}: {part:?} not in {error:?}");
        }
    }
}

#[test]
fn items_that_do_not_fit_the_tables_are_refused() -> io::Result<()> {
    let codec = GlyphCodec::english()?;
    let records = item_table();
    let names = name_table(&codec)?;
    let outside = parse_items("[[item]]\nnumber = 8\nkind = 7\n")?;
    let error = error_text(apply_item_records(&records, &outside));
    assert!(error.contains("line 2: item 8"), "{error}");
    let error = error_text(apply_item_names(&names, &outside, &codec, BUILD));
    assert!(error.is_empty(), "no name, no change: {error}");
    let long = parse_items("[[item]]\nnumber = 1\nname = \"ABCDEFGHIJKLMNOPQRSTUV\"\n")?;
    let error = error_text(apply_item_names(&names, &long, &codec, BUILD));
    assert!(
        error.contains("line 2: item 1")
            && error.contains("`name`")
            && error.contains("at most 21"),
        "{error}"
    );
    let snowman = parse_items("[[item]]\nnumber = 1\nname = \"Snow \u{2603}\"\n")?;
    let error = error_text(apply_item_names(&names, &snowman, &codec, BUILD));
    assert!(error.contains('\u{2603}'), "{error}");
    assert!(export_items(&records, &names, &[8], &codec, BUILD).is_err());
    Ok(())
}
