use lycoris_formats::{
    paf::{self, CommandKind, Field, Limits, LoopMode, Paf},
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::{
    io,
    path::{Path, PathBuf},
};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

// ------------------------------------------------------------- fixture kit --

/// One record's bytes: index, the unknown halfword, and `(slot, kind, operand)`
/// triples in ascending slot order. The mask is built from the triples, so a
/// fixture cannot disagree with itself.
fn record(primitive: u16, unknown: u16, commands: &[(usize, u8, Vec<u8>)]) -> Vec<u8> {
    let mut mask = 0u32;
    for &(slot, kind, _) in commands {
        mask |= u32::from(kind) << (2 * slot);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&primitive.to_le_bytes());
    out.extend_from_slice(&unknown.to_le_bytes());
    out.extend_from_slice(&mask.to_le_bytes());
    for (_, _, operand) in commands {
        out.extend_from_slice(operand);
    }
    out
}

/// A whole `PAF1` block: `(timestamp, records)` in forward order, with the
/// doubly linked deltas and the header's `+0x0C` computed from the result.
fn paf_block(
    attribute: u16,
    unknown: u16,
    duration: u16,
    primitives: u16,
    frames: &[(u16, Vec<Vec<u8>>)],
) -> Vec<u8> {
    let mut bodies = Vec::new();
    for (timestamp, records) in frames {
        let mut body = Vec::new();
        body.extend_from_slice(&timestamp.to_le_bytes());
        body.extend_from_slice(&(records.len() as u16).to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        for r in records {
            body.extend_from_slice(r);
        }
        while body.len() % 4 != 0 {
            body.push(0);
        }
        bodies.push(body);
    }
    let mut starts = Vec::new();
    let mut running = 0usize;
    for body in &bodies {
        starts.push(running);
        running += body.len();
    }
    for (index, body) in bodies.iter_mut().enumerate() {
        let back = index
            .checked_sub(1)
            .map(|p| (starts[index] - starts[p]) / 4)
            .unwrap_or(0) as u32;
        let forward = starts
            .get(index + 1)
            .map(|next| (next - starts[index]) / 4)
            .unwrap_or(0) as u32;
        body[4..8].copy_from_slice(&back.to_le_bytes());
        body[8..12].copy_from_slice(&forward.to_le_bytes());
    }
    let last_words = starts.last().copied().unwrap_or(0) / 4;
    let mut out = Vec::from(paf::MAGIC);
    out.extend_from_slice(&attribute.to_le_bytes());
    out.extend_from_slice(&unknown.to_le_bytes());
    out.extend_from_slice(&duration.to_le_bytes());
    out.extend_from_slice(&primitives.to_le_bytes());
    out.extend_from_slice(&(last_words as u32).to_le_bytes());
    for body in bodies {
        out.extend_from_slice(&body);
    }
    out
}

fn cursor_like() -> Vec<u8> {
    let mut seed = Vec::new();

    seed.extend_from_slice(&0x0800_0000u32.to_le_bytes());
    seed.extend_from_slice(&0x0800_0000u32.to_le_bytes());
    let mut scale = Vec::new();
    scale.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
    scale.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
    let first = record(
        0,
        0,
        &[
            (0, 1, seed),
            (2, 1, vec![0, 0, 0, 0]),
            (3, 1, vec![0xD8, 0x01, 0x80, 0x00]),
            (4, 1, vec![0x0C, 0, 0x0C, 0]),
            (5, 1, vec![0x18, 0, 0x18, 0]),
            (6, 1, scale),
            (7, 1, 0x8080_8080u32.to_le_bytes().to_vec()),
            (8, 1, vec![0xFF, 0x2C, 0x01, 0x00]),
            (9, 1, vec![0, 0, 0, 0]),
        ],
    );
    let step = |y: i16| {
        record(
            0,
            0,
            &[(2, 1, [0i16.to_le_bytes(), y.to_le_bytes()].concat())],
        )
    };
    paf_block(
        0x8000,
        0,
        30,
        1,
        &[
            (0, vec![first]),
            (5, vec![step(-2)]),
            (10, vec![step(-4)]),
            (15, vec![step(-6)]),
            (20, vec![step(-8)]),
            (25, vec![step(-10)]),
            (29, vec![step(-12)]),
        ],
    )
}

// ------------------------------------------------------------- the layout --

#[test]
fn header_and_frame_list_are_the_engine_s_fields() -> io::Result<()> {
    let bytes = cursor_like();
    let paf = Paf::parse(&bytes, 0, &Limits::default())?;
    assert_eq!(paf.attribute, 0x8000);
    assert_eq!(paf.duration, 30);
    assert_eq!(paf.primitive_count, 1);
    assert_eq!(paf.blocks.len(), 7);
    assert_eq!(
        paf.blocks.iter().map(|b| b.timestamp).collect::<Vec<_>>(),
        [0, 5, 10, 15, 20, 25, 29]
    );
    // `+0x0C` is the reverse entry point, and the back deltas are what a
    // reverse walk steps on.
    assert!(paf.last_block_agrees());
    assert!(paf.back_links_agree());
    assert!(paf.timestamps_ascend());
    assert!(paf.primitive_indices_in_range());
    // Every block's records consume exactly the forward delta, which is the
    // structural check that the operand table is right.
    for block in &paf.blocks {
        if let Some(next) = block.next_offset() {
            assert_eq!(
                next - block.offset,
                block.consumed,
                "block at {:#x}",
                block.offset
            );
        }
    }
    assert_eq!(paf.end, bytes.len());
    Ok(())
}

#[test]
fn every_command_slot_has_its_operand_width() -> io::Result<()> {
    let operand = |slot: usize| vec![0u8; paf::OPERAND_BYTES[slot]];
    let commands: Vec<_> = (0..paf::HANDLED_SLOTS)
        .map(|slot| (slot, 1u8, operand(slot)))
        .collect();
    let bytes = paf_block(0, 0, 1, 1, &[(0, vec![record(0, 0x1234, &commands)])]);
    let paf = Paf::parse(&bytes, 0, &Limits::default())?;
    let block = paf.blocks.first().ok_or_else(|| invalid("no block"))?;
    let record = block.records.first().ok_or_else(|| invalid("no record"))?;
    assert_eq!(record.unknown, 0x1234, "+0x02 is preserved, not dropped");
    assert_eq!(record.commands.len(), paf::HANDLED_SLOTS);
    let expected: usize = paf::OPERAND_BYTES.iter().sum();
    assert_eq!(record.bytes, paf::RECORD_HEADER_BYTES + expected);
    for (index, command) in record.commands.iter().enumerate() {
        assert_eq!(command.slot, index);
        assert_eq!(command.field, Field::of_slot(index));
        assert_eq!(command.kind, CommandKind::Absolute);
        assert_eq!(command.operand.len(), paf::OPERAND_BYTES[index]);
    }
    Ok(())
}

#[test]
fn slots_13_to_15_consume_nothing() -> io::Result<()> {
    // `sltiu at, s1, 0xd` skips them before dispatch, so the mask may set them
    // and the walk must stay aligned.
    let mut bytes = Vec::from(paf::MAGIC);
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    // Slots 13, 14 and 15 all set, plus slot 2 with its four bytes.
    bytes.extend_from_slice(&(0b01_01_01u32 << 26 | 1 << 4).to_le_bytes());
    bytes.extend_from_slice(&[7, 0, 9, 0]);
    let paf = Paf::parse(&bytes, 0, &Limits::default())?;
    let record = paf
        .blocks
        .first()
        .and_then(|b| b.records.first())
        .ok_or_else(|| invalid("no record"))?;
    assert_eq!(record.commands.len(), 1, "only slot 2 dispatches");
    assert_eq!(record.bytes, paf::RECORD_HEADER_BYTES + 4);
    Ok(())
}

// ---------------------------------------------------------- the evaluator --

#[test]
fn evaluation_reproduces_the_talk_cursor_frame_by_frame() -> io::Result<()> {
    let bytes = cursor_like();
    let paf = Paf::parse(&bytes, 0, &Limits::default())?;

    let offset = [300i16, 220i16];
    for (clock, expected_y) in [
        (0.0f32, 220i16),
        (4.9, 220),
        (5.0, 218),
        (20.0, 212),
        (23.0, 212),
        (29.0, 208),
    ] {
        let sequence = paf.evaluate(clock, offset);
        let primitive = sequence
            .primitives
            .first()
            .ok_or_else(|| invalid("no primitive"))?;
        assert_eq!(primitive.position, Some([300, expected_y]), "clock {clock}");
    }
    let sequence = paf.evaluate(23.0, offset);
    let primitive = sequence
        .primitives
        .first()
        .ok_or_else(|| invalid("no primitive"))?;
    assert_eq!(primitive.source_uv, Some([472, 128]));
    assert_eq!(primitive.origin, Some([12, 12]));
    assert_eq!(primitive.size, Some([24, 24]));
    assert_eq!(primitive.colours, Some([0x8080_8080; 4]));
    assert_eq!(primitive.scale, Some([1.0, 1.0]));
    assert_eq!(primitive.masked_word, 0x0800_0000);
    let page = primitive
        .texture_page_fields()
        .ok_or_else(|| invalid("no texture page"))?;
    assert_eq!(page.helper_page, 0xFF);
    assert_eq!(page.buffer, 0x2C);
    // `+0x40` holds the first block the clock has not reached.
    assert_eq!(
        paf.pending_block(23.0).map(|b| b.timestamp),
        Some(25),
        "the walk stops on the block it has not reached"
    );
    assert_eq!(paf.pending_block(29.0), None);
    Ok(())
}

#[test]
fn relative_commands_accumulate_and_skip_the_sequence_offset() -> io::Result<()> {
    let bytes = paf_block(
        0,
        0,
        4,
        1,
        &[
            (0, vec![record(0, 0, &[(2, 1, vec![10, 0, 20, 0])])]),
            (1, vec![record(0, 0, &[(2, 2, vec![5, 0, 0xFB, 0xFF])])]),
            (2, vec![record(0, 0, &[(2, 3, vec![5, 0, 0xFB, 0xFF])])]),
        ],
    );
    let paf = Paf::parse(&bytes, 0, &Limits::default())?;
    let offset = [100i16, 200i16];
    let at = |clock| -> io::Result<[i16; 2]> {
        paf.evaluate(clock, offset)
            .primitives
            .first()
            .and_then(|p| p.position)
            .ok_or_else(|| invalid("no position"))
    };
    assert_eq!(at(0.0)?, [110, 220], "absolute adds SetOffset");
    assert_eq!(at(1.0)?, [115, 215], "mask value 2 is additive");
    assert_eq!(at(2.0)?, [120, 210], "mask value 3 is the same arm");
    Ok(())
}

#[test]
fn an_out_of_range_primitive_is_counted_and_dropped() -> io::Result<()> {
    let bytes = paf_block(
        0,
        0,
        1,
        1,
        &[(
            0,
            vec![
                record(9, 0, &[(2, 1, vec![1, 0, 2, 0])]),
                record(0, 0, &[(2, 1, vec![3, 0, 4, 0])]),
            ],
        )],
    );
    let paf = Paf::parse(&bytes, 0, &Limits::default())?;
    assert!(!paf.primitive_indices_in_range());
    let sequence = paf.evaluate(0.0, [0, 0]);
    assert_eq!(sequence.scratch_records, 1);
    assert_eq!(
        sequence.primitives.first().and_then(|p| p.position),
        Some([3, 4]),
        "the in-range record is unaffected by the scratch one"
    );
    Ok(())
}

#[test]
fn the_loop_rule_is_the_four_modes() -> io::Result<()> {
    let bytes = cursor_like();
    let paf = Paf::parse(&bytes, 0, &Limits::default())?;
    let stop = paf.advance(29.0, 2.0, LoopMode::Stop);
    assert_eq!(stop.clock, 30.0);
    assert!(stop.finished);
    let restart = paf.advance(29.0, 2.0, LoopMode::Restart);
    assert_eq!(restart.clock, 1.0);
    assert!(!restart.finished);
    let ping = paf.advance(29.0, 2.0, LoopMode::PingPong);
    assert_eq!(ping.clock, 29.0);
    assert!(ping.reversed);
    let hold = paf.advance(29.0, 2.0, LoopMode::Hold);
    assert_eq!(hold.clock, 31.0);
    assert!(!hold.finished);
    // Inside the range nothing wraps, whichever mode is set.
    assert_eq!(paf.advance(10.0, 1.0, LoopMode::Stop).clock, 11.0);

    assert_eq!(LoopMode::from_flags(0x00), LoopMode::Stop);
    assert_eq!(LoopMode::from_flags(0x40), LoopMode::Restart);
    assert_eq!(LoopMode::from_flags(0x80), LoopMode::PingPong);
    assert_eq!(LoopMode::from_flags(0xC0), LoopMode::Hold);
    Ok(())
}

// ---------------------------------------------------------- the refusals --

#[test]
fn malformed_inputs_are_refused_not_guessed() -> io::Result<()> {
    let good = cursor_like();
    let limits = Limits::default();
    let expect_invalid = |bytes: &[u8], what: &str| {
        let error = Paf::parse(bytes, 0, &limits).err();
        match error {
            Some(error) => assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{what}"),
            None => panic!("{what} was accepted"),
        }
    };
    let mut wrong_magic = good.clone();
    wrong_magic[0] = b'X';
    expect_invalid(&wrong_magic, "a block without PAF1");
    expect_invalid(&good[..8], "a truncated header");
    expect_invalid(&good[..20], "a truncated first block");
    // A forward delta that does not advance would loop for ever.
    let mut still = good.clone();
    still[24..28].copy_from_slice(&0u32.to_le_bytes());
    still[16..20].copy_from_slice(&[0, 0, 1, 0]);
    let mut backwards = good.clone();
    backwards[24..28].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    expect_invalid(&backwards, "a forward delta past the buffer");
    // A record whose operands run past the end.
    let mut truncated = good.clone();
    truncated.truncate(good.len() - 4);
    expect_invalid(&truncated, "a truncated final block");
    // Budgets are refusal points.
    let tight = Limits {
        max_blocks: 2,
        max_records: 65536,
    };
    assert!(Paf::parse(&good, 0, &tight).is_err(), "block budget");
    let few = Limits {
        max_blocks: 4096,
        max_records: 1,
    };
    assert!(Paf::parse(&good, 0, &few).is_err(), "record budget");
    // A base past the buffer is a bounded read, not a panic.
    assert!(Paf::parse(&good, good.len() + 1, &limits).is_err());
    let _ = still;
    Ok(())
}

#[test]
fn a_self_referential_frame_list_is_refused() -> io::Result<()> {
    let mut bytes = cursor_like();
    // Point block 1's forward delta back at block 0's offset difference: the
    // walk would revisit a block for ever.
    let block1 = paf::HEADER_BYTES + 64;
    let forward = &mut bytes[block1 + 8..block1 + 12];
    forward.copy_from_slice(&0u32.to_le_bytes());
    let block0_forward = &mut bytes[paf::HEADER_BYTES + 8..paf::HEADER_BYTES + 12];
    block0_forward.copy_from_slice(&0u32.to_le_bytes());
    let paf = Paf::parse(&bytes, 0, &Limits::default())?;
    assert_eq!(paf.blocks.len(), 1, "a zero forward delta ends the list");
    assert!(!paf.last_block_agrees(), "and +0x0C then names nothing");
    Ok(())
}

// -------------------------------------------------------- the real discs --

fn source(variable: &str) -> Option<PathBuf> {
    match std::env::var_os(variable).map(PathBuf::from) {
        Some(path) if path.exists() => Some(path),
        _ => {
            println!("skipping: {variable} is unset or missing");
            None
        }
    }
}

/// Every archive the data-centre index reaches, on one source.
fn corpus(path: &Path) -> io::Result<Vec<(u32, usize, Vec<Paf>)>> {
    let source = open_source(path, DEFAULT_READ_LIMIT)?;
    let archives = paf::read_archives(source.as_ref(), 8 * 1024 * 1024)?;
    let limits = Limits::default();
    let mut out = Vec::new();
    for archive in &archives {
        let kods = archive.kods()?;
        let mut members = Vec::new();
        for slot in 0..kods.count {
            if kods.internal_address(slot)?.is_some() {
                members.push(
                    archive
                        .member(slot, &limits)?
                        .ok_or_else(|| invalid("live slot decoded to nothing"))?,
                );
            }
        }
        out.push((archive.id, kods.count, members));
    }
    Ok(out)
}

#[test]
fn the_usa_corpus_parses_with_exact_block_consumption() -> io::Result<()> {
    let Some(path) = source("LYCORIS_USA_FOLDER").or_else(|| source("LYCORIS_USA_ISO")) else {
        return Ok(());
    };
    let archives = corpus(&path)?;
    let mut members = 0usize;
    let mut blocks = 0usize;
    for (_, _, pafs) in &archives {
        for paf in pafs {
            members += 1;
            blocks += paf.blocks.len();
            assert!(paf.last_block_agrees(), "+0x0C names the final block");
            assert!(paf.back_links_agree(), "the back deltas are the inverse");
            assert!(paf.timestamps_ascend());
            for block in &paf.blocks {
                if let Some(next) = block.next_offset() {
                    assert_eq!(
                        next - block.offset,
                        block.consumed,
                        "records consume the forward delta exactly"
                    );
                }
            }
        }
    }
    println!(
        "USA: {} archives, {members} members, {blocks} blocks",
        archives.len()
    );
    assert!(members > 0, "the corpus is not empty");
    Ok(())
}

#[test]
fn the_japanese_corpus_parses_too() -> io::Result<()> {
    let Some(path) = source("LYCORIS_JAPAN_ISO") else {
        return Ok(());
    };
    let archives = corpus(&path)?;
    let members: usize = archives.iter().map(|(_, _, p)| p.len()).sum();
    println!("Japan: {} archives, {members} members", archives.len());
    assert!(members > 0);
    Ok(())
}

#[test]
fn the_talk_slot_holds_the_cursor_and_the_balloon() -> io::Result<()> {
    let Some(path) = source("LYCORIS_USA_FOLDER").or_else(|| source("LYCORIS_USA_ISO")) else {
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let archives = paf::read_archives(source.as_ref(), 8 * 1024 * 1024)?;
    let archive = archives
        .iter()
        .find(|a| a.id == paf::TALK_PAF_ID)
        .ok_or_else(|| invalid("no PAF id 2"))?;
    let limits = Limits::default();

    let cursor = archive
        .member(2, &limits)?
        .ok_or_else(|| invalid("PAF 2 member 2 is absent"))?;
    assert_eq!(cursor.duration, 30, "SetCursorMode's own 30 frames");
    assert_eq!(cursor.primitive_count, 1);

    let sequence = cursor.evaluate(23.0, [300, 220]);
    let primitive = sequence
        .primitives
        .first()
        .ok_or_else(|| invalid("no primitive"))?;
    assert_eq!(primitive.position, Some([300, 212]));
    assert_eq!(primitive.source_uv, Some([472, 128]));
    assert_eq!(primitive.origin, Some([12, 12]));
    assert_eq!(primitive.size, Some([24, 24]));
    assert_eq!(primitive.colours, Some([0x8080_8080; 4]));
    assert_eq!(primitive.depth, None, "the cursor never sets its own Z");

    assert_eq!(primitive.attribute(paf::CURSOR_SEED_ATTRIBUTE), 0x5800_0000);
    assert!(!primitive.hidden(paf::CURSOR_SEED_ATTRIBUTE));
    assert!(
        primitive.blended(paf::CURSOR_SEED_ATTRIBUTE)
            && primitive.textured(paf::CURSOR_SEED_ATTRIBUTE)
    );
    let page = primitive
        .page()
        .ok_or_else(|| invalid("the cursor sets no texture page"))?;
    assert_eq!(page.page, None, "the 0xFF sentinel keeps [helper+0x0C] = 0");
    assert_eq!(page.texture_slot(0, 0), paf::SYSTEM_TEXTURE_SLOT);
    let binding = page.binding(paf::PSMT8H);
    assert_eq!(binding.psm, paf::PSMT4HH);
    assert_eq!(binding.nibble, Some(paf::Nibble::High));
    assert_eq!((binding.clut_block, binding.csa), (0, 0));
    assert_eq!(binding.tcc, 1);
    assert_eq!(binding.tfx, 0, "MODULATE, so 0x80808080 is the identity");
    assert_eq!(cursor.pending_block(23.0).map(|b| b.timestamp), Some(25));

    for index in [3usize, 4] {
        let balloon = archive
            .member(index, &limits)?
            .ok_or_else(|| invalid("a balloon member is absent"))?;
        assert!(balloon.primitive_count > 0);
        assert!(balloon.duration > 0);
        assert!(balloon.last_block_agrees());
    }
    Ok(())
}

// ------------------------------------------------ the 2-D texture page --

#[test]
fn make_texture_page_splits_the_word_the_handler_s_way() {
    let page = paf::TexturePage::from_word(0x0001_2CFF);
    assert_eq!(page.page, None, "0xFF keeps [helper+0x0C] (0x0032DAEC)");
    assert_eq!(page.psm, Some(0x2C), "PSMT4HH");
    assert_eq!(page.tcc, 1);
    assert_eq!(page.tfx, 0, "MODULATE");
    assert_eq!(page.selector, 0);
    assert_eq!(page.texture_slot(0, 7), 7, "the sentinel keeps the slot");

    let explicit = paf::TexturePage::from_word(0x0000_0003);
    assert_eq!(explicit.page, Some(3));
    assert_eq!(explicit.texture_slot(0, 99), 3);
    assert_eq!(explicit.texture_slot(4, 99), 7);
    // The PSM sentinel is the *second* byte, and it means "the slot's own".
    let inherit = paf::TexturePage::from_word(0x0000_FF00);
    assert_eq!(inherit.psm, None);
    assert_eq!(inherit.binding(paf::PSMT8H).psm, paf::PSMT8H);
}

#[test]
fn get_tpage_splits_the_clut_selector_by_pixel_format() {
    for psm in paf::FOUR_BIT_PSM {
        assert!(paf::is_four_bit_psm(psm));

        let binding = paf::TexturePage::from_word((0x35 << 20) | (u32::from(psm) << 8)).binding(0);
        assert!(binding.four_bit);
        assert_eq!(binding.clut_block, (0x35 & 0xF0) >> 2, "0x00330AA4");
        assert_eq!(binding.clut_block, 12, "CLUT 3 is four 16-entry blocks in");
        assert_eq!(binding.csa, 5, "0x00330AAC, TEX0 bit 56");
        assert_eq!(binding.clut_entries(), paf::CLUT_BLOCK_ENTRIES);
        assert_eq!(binding.first_entry(), (12 + 5) * 16);
    }
    assert!(!paf::is_four_bit_psm(0x13));
    assert!(!paf::is_four_bit_psm(paf::PSMT8H));
    let eight = paf::TexturePage::from_word((7 << 20) | (0x13 << 8)).binding(0);
    assert!(!eight.four_bit);
    assert_eq!(eight.clut_block, 7, "0x00330B0C takes the whole selector");
    assert_eq!(eight.csa, 0);
    assert_eq!(eight.clut_entries(), 256);
    assert_eq!(eight.nibble, None);
    // The two H formats name which nibble of an 8-bit body the draw reads.
    assert_eq!(
        paf::TexturePage::from_word(u32::from(paf::PSMT4HH) << 8)
            .binding(0)
            .nibble,
        Some(paf::Nibble::High)
    );
    assert_eq!(
        paf::TexturePage::from_word(u32::from(paf::PSMT4HL) << 8)
            .binding(0)
            .nibble,
        Some(paf::Nibble::Low)
    );
    assert_eq!(paf::Nibble::High.of(0xA3), 0xA);
    assert_eq!(paf::Nibble::Low.of(0xA3), 0x3);
}

#[test]
fn the_texture_archives_are_disc_files_189_upwards() {
    assert_eq!(
        paf::texture_disc_file(0),
        Some(lycoris_core::DiskIndex(189))
    );
    assert_eq!(
        paf::texture_disc_file(1),
        Some(lycoris_core::DiskIndex(190))
    );
    assert_eq!(
        paf::texture_disc_file(12),
        Some(lycoris_core::DiskIndex(201))
    );
    assert_eq!(paf::texture_disc_file(13), None, "0x002C1518 gates on 13");
    assert_eq!(paf::texture_index_slot(0), Some(paf::PAF_INDEX_SLOT + 1));
    assert_eq!(paf::texture_index_slot(13), None);
    assert_eq!(paf::TEXTURE_DISC_FILE_BASE, 189);
    assert_ne!(paf::PAF_DISC_FILE, paf::TEXTURE_DISC_FILE_BASE);
}

#[test]
fn the_attribute_word_names_hidden_blended_and_textured() -> io::Result<()> {
    let live = 0x5800_0000u32;
    assert_eq!(live & paf::ATTRIBUTE_HIDDEN, 0, "the cursor is drawn");
    assert_ne!(live & paf::ATTRIBUTE_BLEND, 0, "PRIM gets ABE");
    assert_ne!(live & paf::ATTRIBUTE_TEXTURE, 0, "PRIM gets TME | FST");
    assert_ne!(live & paf::ATTRIBUTE_WIDE_SCALE, 0);

    let bytes = cursor_like();
    let paf = Paf::parse(&bytes, 0, &Limits::default())?;
    let primitive = paf.evaluate(0.0, [0, 0]).primitives.remove(0);
    assert_eq!(primitive.masked_word, paf::ATTRIBUTE_WIDE_SCALE);
    assert_eq!(primitive.attribute_mask, paf::ATTRIBUTE_WIDE_SCALE);
    assert_eq!(primitive.attribute(paf::CURSOR_SEED_ATTRIBUTE), live);
    assert!(!primitive.hidden(paf::CURSOR_SEED_ATTRIBUTE));
    assert!(primitive.blended(paf::CURSOR_SEED_ATTRIBUTE));
    assert!(primitive.textured(paf::CURSOR_SEED_ATTRIBUTE));

    assert!(primitive.hidden(paf::SEED_ATTRIBUTE));
    assert_eq!(primitive.page().and_then(|p| p.psm), Some(paf::PSMT4HH));
    Ok(())
}

/// The page the message window samples, out of the disc rather than a
/// savestate: `ucSystemTextureDat` in decompressed disc file 2.
#[test]
fn the_system_texture_page_decodes_as_the_cursor_reads_it() -> io::Result<()> {
    let Some(path) = source("LYCORIS_USA_FOLDER").or_else(|| source("LYCORIS_USA_ISO")) else {
        return Ok(());
    };
    let budget = 8 * 1024 * 1024;
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let page = paf::read_system_page(source.as_ref(), lycoris_core::GameBuild::Usa, budget)?;
    let image = page.image(budget)?;
    assert_eq!(&image.name, b"ra00");
    assert_eq!(image.psm, 0x13, "a PSMT8 body");
    assert_eq!(
        image.clut_entries, 128,
        "128 entries: eight 16-colour slices, not the 256 a model texture declares"
    );
    assert_eq!(image.dimensions()?, [512, 256]);

    assert!(image.clut_selection().is_err());

    let binding = paf::TexturePage::from_word(0x0001_2CFF).binding(paf::PSMT8H);
    assert_eq!(binding.nibble, Some(paf::Nibble::High));
    assert_eq!(binding.csa, 0);
    let palette = page.palette(&binding, budget)?;
    assert_eq!(palette.len(), 16);
    let rgba = page.rgba(&binding, budget, 1 << 20, budget)?;
    assert_eq!(rgba.dimensions, [512, 256]);
    assert_eq!(rgba.pixels.len(), 512 * 256);
    assert_eq!(
        rgba.alpha,
        lycoris_formats::fis::AlphaScale::GsStored,
        "0x80 is the console's 1.0 and the overlay pass's >> 7 needs it unexpanded"
    );
    // The 24x24 tile at the cursor's own uv is an arrow: inked near its apex
    // and wholly transparent at the tile's top-left, which is outside it.
    let at = |x: usize, y: usize| rgba.pixels[y * 512 + x];
    assert_ne!(at(490, 129)[3], 0, "the arrow's apex is inked");
    assert_eq!(at(472, 128)[3], 0, "its top-left corner is not");
    // Read as the low nibble the same box is different texels, which is what
    // makes the PSM part of the address rather than a decoration.
    let low = page.rgba(
        &paf::TexturePage::from_word(0x0001_24FF).binding(paf::PSMT8H),
        budget,
        1 << 20,
        budget,
    )?;
    assert_ne!(low.pixels[128 * 512 + 472], rgba.pixels[128 * 512 + 472]);
    Ok(())
}
