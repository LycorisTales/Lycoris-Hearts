use lycoris_formats::chain::Segment;
#[test]
fn influence_runs_preserve_raw_bones_and_weights_and_enforce_totals() -> std::io::Result<()> {
    fn decode(
        bytes: &[u8],
        vertices: usize,
        influences: usize,
    ) -> std::io::Result<Vec<lycoris_formats::physique::InfluenceBlock<'_>>> {
        lycoris_formats::physique::Header {
            block_count: 1,
            bone_nodes: vec![0, 1],
            inverse_bind: vec![],
            double_buffered: false,
            blocks: bytes,
        }
        .influence_blocks(vertices, influences)
    }
    let mut data = vec![0u8; 48];
    for (offset, value) in [(0, 48u16), (2, 2), (4, 3), (6, 0x4100)] {
        data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    data[8..12].copy_from_slice(&20u32.to_le_bytes());
    data[12..16].copy_from_slice(&32u32.to_le_bytes());
    data[16..18].copy_from_slice(&[1, 0]);
    data[20..23].copy_from_slice(&[16, 1, 20]);
    for (index, weight) in [0.25f32, 0.75, 1.0].into_iter().enumerate() {
        data[32 + index * 4..36 + index * 4].copy_from_slice(&weight.to_le_bytes());
    }
    let blocks = decode(&data, 2, 3)?;
    assert_eq!(blocks[0].vertices, vec![0..2, 2..3]);
    assert_eq!(blocks[0].bone_references, [16, 1, 20]);
    assert_eq!(blocks[0].bone_slots(2)?, [0, 1, 1]);
    assert!(blocks[0].bone_slots(1).is_err());
    assert_eq!(blocks[0].weight(1)?, 0.75);
    assert_eq!(blocks[0].effective_weight(0, 1)?, 0.75);
    assert!(blocks[0].effective_weight(0, 2).is_err());
    assert!(blocks[0].effective_weight(2, 0).is_err());
    assert!(blocks[0].weight(3).is_err());
    assert!(decode(&data, 1, 3).is_err());
    assert!(decode(&data, 2, 2).is_err());
    // Engine single-bone path does not read this stored weight.
    for raw in [0.0f32.to_bits(), f32::NAN.to_bits(), 0.25f32.to_bits()] {
        data[40..44].copy_from_slice(&raw.to_le_bytes());
        let blocks = decode(&data, 2, 3)?;
        assert_eq!(blocks[0].weight(2)?.to_bits(), raw);
        assert_eq!(blocks[0].effective_weight(1, 0)?, 1.0);
    }
    for invalid_first in [0, 15, 17, 24] {
        data[20] = invalid_first;
        assert!(decode(&data, 2, 3)?[0].bone_slots(2).is_err());
    }
    data[20] = 16;
    data[21] = 128;
    assert!(decode(&data, 2, 3)?[0].bone_slots(256).is_err());
    data[21] = 1;
    data[6] = 1;
    assert!(decode(&data, 2, 3)?[0].bone_slots(2).is_err());
    data[6] = 0;
    let mut blocks = decode(&data, 2, 3)?;
    blocks[0].vertices.clear();
    blocks[0].vertices.push(0..5);
    assert!(blocks[0].bone_slots(2).is_err());
    data[16] = 0;
    assert!(decode(&data, 2, 3).is_err());
    data[16] = 2;
    assert!(decode(&data, 2, 3).is_err());
    data[16] = 1;
    assert!(decode(&data[..47], 2, 3).is_err());
    data[0..2].copy_from_slice(&0u16.to_le_bytes());
    assert!(decode(&data, 2, 3).is_err());
    Ok(())
}

// IDOM modifier records: morph, reflection and RGBA.

use lycoris_formats::physique::{ModifierLimits, parse_morph, parse_reflect};

/// Wrap a payload in a 16-byte chain header, optionally linking to the next.
fn chunk(magic: &[u8; 4], payload: &[u8], next: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(magic);
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    let length = (payload.len() + 16) as u32;
    bytes.extend_from_slice(&if next { length } else { 0 }.to_le_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

fn idom(payload: &[u8]) -> Vec<u8> {
    chunk(b"IDOM", payload, false)
}

fn segment(data: &[u8]) -> Segment<'_> {
    Segment {
        magic: *b"IDOM",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data,
    }
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    if let Some(slot) = bytes.get_mut(at..at + value.len()) {
        slot.copy_from_slice(value);
    }
}

fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    put(bytes, at, &value.to_le_bytes());
}

fn put_f32(bytes: &mut [u8], at: usize, value: f32) {
    put(bytes, at, &value.to_le_bytes());
}

/// Payload of one morph target: three submeshes, two of them covered, one
/// two-quadword delta in each covered block.
fn morph_payload() -> Vec<u8> {
    let mut payload = vec![0u8; 0x90];
    put_u32(&mut payload, 0x00, 7); // id
    put_u32(&mut payload, 0x04, 3); // block count (submeshes)
    put_u32(&mut payload, 0x08, 2); // set count
    put_u32(&mut payload, 0x0c, 0x30); // block list offset
    put_u32(&mut payload, 0x10, 0xdead_beef); // unknown, preserved
    put_f32(&mut payload, 0x14, 150.0); // initial, deliberately above the clamp
    put_f32(&mut payload, 0x18, 0.0); // low
    put_f32(&mut payload, 0x1c, 100.0); // high
    put_u32(&mut payload, 0x20, 0b101); // submeshes 0 and 2
    for (block, submesh) in [(0x30usize, 0u32), (0x60, 2)] {
        put_u32(&mut payload, block, 1); // entries
        put_u32(&mut payload, block + 4, submesh);
        put_u32(&mut payload, block + 8, 0x30); // size the cursor advances by
        put_u32(&mut payload, block + 0x0c, 0xa5a5_a5a5); // unknown, preserved
        put_f32(&mut payload, block + 0x10, 1.0 + submesh as f32);
        put_f32(&mut payload, block + 0x14, 2.0);
        put_f32(&mut payload, block + 0x18, 3.0);
        put_f32(&mut payload, block + 0x20, 0.5);
        put_f32(&mut payload, block + 0x24, 0.25);
        put_f32(&mut payload, block + 0x28, 0.125);
        put_u32(&mut payload, block + 0x2c, 41 + submesh); // vertex index in w
    }
    payload
}

#[test]
fn morph_header_blocks_and_clamp_follow_the_engine() -> std::io::Result<()> {
    let data = idom(&morph_payload());
    let limits = ModifierLimits::default();
    let target = parse_morph(&segment(&data), limits)?;
    assert_eq!(target.id, 7);
    assert_eq!(target.selection.count, 3);
    assert_eq!(target.selection.set_count, 2);
    assert!(!target.selection.dense());
    assert_eq!(target.selection.mask_words(), [0b101]);
    assert_eq!(target.selection.mask_bytes(), 4);
    assert_eq!(target.unknown_10, 0xdead_beef);
    assert_eq!(target.list_offset, 0x30);

    assert_eq!(target.clamp_weight(150.0), 100.0);
    assert_eq!(target.clamp_weight(-5.0), 0.0);
    assert_eq!(target.clamp_weight(42.0), 42.0);
    assert_eq!(target.initial_clamped(), 100.0);
    assert_eq!(target.initial, 150.0);
    // The mask decides which submeshes get a block, in ascending order.
    assert!(target.selection.covers(0)?);
    assert!(!target.selection.covers(1)?);
    assert!(target.selection.covers(2)?);
    assert!(target.selection.covers(3).is_err());
    assert_eq!(target.selection.selected()?, [0, 2]);
    let blocks = target.blocks(limits)?;
    assert_eq!(blocks.len(), 2);
    // The block's own +0x04 word repeats the submesh the mask walk implies.
    assert_eq!(blocks[1].index, 2);
    assert_eq!(blocks[1].offset, 0x30);
    assert_eq!(blocks[0].unknown_0c, 0xa5a5_a5a5);
    let deltas = blocks[1].morph_deltas(limits.entries)?;
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].position, [3.0, 2.0, 3.0]);
    assert_eq!(deltas[0].position_w, 0.0);
    assert_eq!(deltas[0].normal, [0.5, 0.25, 0.125]);
    assert_eq!(deltas[0].vertex, 43);
    assert_eq!(blocks[0].morph_deltas(limits.entries)?[0].vertex, 41);
    assert!(blocks[0].morph_deltas(0).is_err());
    Ok(())
}

#[test]
fn morph_rejects_malformed_headers_lists_and_blocks() -> std::io::Result<()> {
    let limits = ModifierLimits::default();
    // A non-IDOM segment is refused before anything is read.
    let data = idom(&morph_payload());
    let mut wrong = segment(&data);
    wrong.magic = *b"FPS\0";
    assert!(parse_morph(&wrong, limits).is_err());
    // Header shorter than the fixed fields, and a segment with no payload.
    assert!(parse_morph(&segment(&data[..0x2c]), limits).is_err());
    assert!(parse_morph(&segment(&data[..8]), limits).is_err());
    // The mask must fit: three submeshes need one word at +0x20.
    assert!(parse_morph(&segment(&data[..16 + 0x22]), limits).is_err());
    // A block list starting past the payload.
    let mut payload = morph_payload();
    put_u32(&mut payload, 0x0c, 0x1000);
    assert!(parse_morph(&segment(&idom(&payload)), limits).is_err());
    // A submesh count over the caller's budget.
    let data = idom(&morph_payload());
    assert!(
        parse_morph(
            &segment(&data),
            ModifierLimits {
                records: 2,
                ..limits
            }
        )
        .is_err()
    );
    // A block claiming less than its own header, and one running past the list.
    for size in [0u32, 15, 0x1000] {
        let mut payload = morph_payload();
        put_u32(&mut payload, 0x30 + 8, size);
        let data = idom(&payload);
        assert!(
            parse_morph(&segment(&data), limits)?
                .blocks(limits)
                .is_err()
        );
    }
    // Two covered submeshes but only one block stored.
    let mut payload = morph_payload();
    payload.truncate(0x60);
    let data = idom(&payload);
    assert!(
        parse_morph(&segment(&data), limits)?
            .blocks(limits)
            .is_err()
    );
    // Entry counts are budgeted, not trusted.
    let mut payload = morph_payload();
    put_u32(&mut payload, 0x30, 0xffff_ffff);
    let data = idom(&payload);
    assert!(
        parse_morph(&segment(&data), limits)?
            .blocks(limits)
            .is_err()
    );
    // A block budget lower than the covered-record count.
    let data = idom(&morph_payload());
    assert!(
        parse_morph(&segment(&data), limits)?
            .blocks(ModifierLimits {
                blocks: 1,
                ..limits
            })
            .is_err()
    );
    Ok(())
}

#[test]
fn reflect_reads_a_word_count_and_a_mask_at_0x10() -> std::io::Result<()> {
    let limits = ModifierLimits::default();
    let mut payload = vec![0u8; 0x60];
    // Forty records, all of them set: the engine's dense path. A reader that
    // took the counts as halfwords at +0x00/+0x02 would see set_count 0 here.
    put_u32(&mut payload, 0x00, 40);
    put_u32(&mut payload, 0x04, 40);
    put_u32(&mut payload, 0x08, 0x20);
    put_u32(&mut payload, 0x0c, 0x1234_5678);
    put_u32(&mut payload, 0x10, 0);
    put_u32(&mut payload, 0x14, 0);
    put_u32(&mut payload, 0x20, 3); // one block: three entries
    put_u32(&mut payload, 0x28, 0x40); // its size
    let data = idom(&payload);
    let reflect = parse_reflect(&segment(&data), limits)?;
    assert_eq!(reflect.selection.count, 40);
    assert_eq!(reflect.selection.set_count, 40);
    assert!(reflect.selection.dense());
    // ceil(40 / 32) words, the engine's (count + 31) >> 5.
    assert_eq!(reflect.selection.mask_words().len(), 2);
    assert_eq!(reflect.unknown_0c, 0x1234_5678);
    assert_eq!(reflect.list_offset, 0x20);
    // A dense modifier covers every record without consulting the zeroed mask.
    assert_eq!(reflect.selection.selected()?.len(), 40);
    assert!(reflect.selection.covers(39)?);
    assert!(reflect.selection.covers(40).is_err());
    // Forty covered records need forty blocks; only one is stored.
    assert!(reflect.blocks(limits).is_err());
    // Sparse: one record set out of forty, one block.
    put_u32(&mut payload, 0x04, 1);
    put_u32(&mut payload, 0x14, 1 << 5); // record 37
    put_u32(&mut payload, 0x10, 0);
    let data = idom(&payload);
    let reflect = parse_reflect(&segment(&data), limits)?;
    assert!(!reflect.selection.dense());
    assert_eq!(reflect.selection.selected()?, [37]);
    let blocks = reflect.blocks(limits)?;
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].count, 3);
    assert_eq!(blocks[0].size, 0x40);
    assert_eq!(blocks[0].payload.len(), 0x30);
    // Budgets and truncation are refused rather than clamped.
    assert!(
        parse_reflect(
            &segment(&data),
            ModifierLimits {
                records: 39,
                ..limits
            }
        )
        .is_err()
    );
    assert!(parse_reflect(&segment(&data[..16 + 0x14]), limits).is_err());
    put_u32(&mut payload, 0x08, 0x100);
    assert!(parse_reflect(&segment(&idom(&payload)), limits).is_err());
    Ok(())
}

#[test]
fn wave_header_mask_and_record_cell_lists_follow_attach_modifier_data() -> std::io::Result<()> {
    use lycoris_formats::physique;
    // 1 x 1 interior: a 3 x 3 grid, 9 mask words, lists from 0x20 + 12*4.
    let mut payload = vec![0u8; 0x20 + 12 * 4 + 16 + 16];
    payload[0..4].copy_from_slice(&1u32.to_le_bytes());
    payload[4..8].copy_from_slice(&1u32.to_le_bytes());
    payload[0x10..0x14].copy_from_slice(&2.0f32.to_le_bytes());
    payload[0x14..0x18].copy_from_slice(&0.5f32.to_le_bytes());
    payload[0x18..0x1c].copy_from_slice(&0.25f32.to_le_bytes());
    payload[0x1c] = 1;
    payload[0x1d] = 0;
    payload[0x20 + 4 * 4..0x20 + 5 * 4].copy_from_slice(&1.0f32.to_le_bytes());
    let lists = 0x20 + 12 * 4;
    // Record 0 has three vertices (6 bytes, padded to 16); record 1 one.
    for (index, cell) in [4u16, 3, 5].into_iter().enumerate() {
        payload[lists + index * 2..lists + index * 2 + 2].copy_from_slice(&cell.to_le_bytes());
    }
    payload[lists + 16..lists + 18].copy_from_slice(&8u16.to_le_bytes());
    let data = idom(&payload);
    let wave = physique::parse_wave(&segment(&data), physique::ModifierLimits::default())?;
    assert_eq!(
        (wave.width, wave.height, wave.stride(), wave.cells()),
        (1, 1, 3, 9)
    );
    assert_eq!((wave.scale, wave.speed, wave.drop), (2.0, 0.5, 0.25));
    assert!(wave.random_drop && !wave.unmasked);
    assert_eq!(wave.mask_word(4)?, 1.0f32.to_bits());
    assert_eq!(wave.record_cells(&[3, 1])?, vec![vec![4, 3, 5], vec![8]]);
    Ok(())
}
