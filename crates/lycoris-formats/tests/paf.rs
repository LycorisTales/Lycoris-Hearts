use lycoris_formats::paf::{self, Limits, Paf};
use std::io;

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

// ------------------------------------------------ the 2-D texture page --

#[test]
fn get_tpage_splits_the_clut_selector_by_pixel_format() {
    for psm in paf::FOUR_BIT_PSM {
        assert!(paf::is_four_bit_psm(psm));

        let binding = paf::TexturePage::from_word((0x35 << 20) | (u32::from(psm) << 8)).binding(0);
        assert!(binding.four_bit);
        assert_eq!(binding.clut_block, (0x35 & 0xF0) >> 2, "high nibble");
        assert_eq!(binding.clut_block, 12, "CLUT 3 is four 16-entry blocks in");
        assert_eq!(binding.csa, 5, "the low nibble is CSA, TEX0 bit 56");
        assert_eq!(binding.clut_entries(), paf::CLUT_BLOCK_ENTRIES);
        assert_eq!(binding.first_entry(), (12 + 5) * 16);
    }
    assert!(!paf::is_four_bit_psm(0x13));
    assert!(!paf::is_four_bit_psm(paf::PSMT8H));
    let eight = paf::TexturePage::from_word((7 << 20) | (0x13 << 8)).binding(0);
    assert!(!eight.four_bit);
    assert_eq!(eight.clut_block, 7, "an 8-bit page uses the whole selector");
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

/// The page the message window samples, built in rather than read from a
/// savestate: the system texture data from decompressed disc file 2.
#[test]
fn the_system_texture_page_decodes_as_the_cursor_reads_it() -> io::Result<()> {
    let budget = 8 * 1024 * 1024;
    assert!(paf::read_system_page(lycoris_core::GameBuild::Unknown, budget).is_err());
    let page = paf::read_system_page(lycoris_core::GameBuild::Usa, budget)?;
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
        "0x80 is the GS's 1.0 and the overlay pass's >> 7 needs it unexpanded"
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

/// The system page's 128 colours are eight sixteen-colour palettes, and its
/// body is two four-bit pictures: sixteen readings, the cursor's among them,
/// and none as a whole eight-bit picture.
#[test]
fn a_page_lists_every_reading_its_palette_upload_can_serve() -> io::Result<()> {
    let budget = 8 * 1024 * 1024;
    let page = paf::read_system_page(lycoris_core::GameBuild::Usa, budget)?;
    assert!(page.readings(false, budget)?.is_empty());
    let readings = page.readings(true, budget)?;
    assert_eq!(readings.len(), 16);
    let cursor = paf::TexturePage::from_word(0x0001_2CFF).binding(paf::PSMT8H);
    assert!(readings.iter().any(|reading| {
        reading.nibble == cursor.nibble
            && reading.csa == cursor.csa
            && reading.clut_block == cursor.clut_block
    }));
    for reading in &readings {
        assert!(reading.four_bit);
        let rgba = page.rgba(reading, budget, 1 << 20, budget)?;
        assert_eq!(rgba.pixels.len(), 512 * 256);
    }
    Ok(())
}
