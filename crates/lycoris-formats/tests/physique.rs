use lycoris_formats::{chain::Segment, physique::parse_header};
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
#[test]
fn bone_header_preserves_indices_matrix_bits_and_checks_spans() -> std::io::Result<()> {
    let mut data = vec![0; 16 + 68 + 16];
    data[16..20].copy_from_slice(&1u32.to_le_bytes());
    data[20..24].copy_from_slice(&1u32.to_le_bytes());
    data[24..28].copy_from_slice(&68u32.to_le_bytes());
    data[28] = 1;
    data[32..36].copy_from_slice(&42u32.to_le_bytes());
    data[36..40].copy_from_slice(&0x80000000u32.to_le_bytes());
    fn segment(data: &[u8]) -> Segment<'_> {
        Segment {
            magic: *b"IDOM",
            offset: 0,
            previous_size: 0,
            next_delta: 0,
            data,
        }
    }
    let header = parse_header(&segment(&data), 1, 1)?;
    assert_eq!(header.bone_nodes, [42]);
    assert_eq!(header.inverse_bind[0][0].to_bits(), 0x80000000);
    assert_eq!(header.inverse_bind_rows(0)?[0][0].to_bits(), 0x80000000);
    assert!(header.inverse_bind_rows(1).is_err());
    assert_eq!(header.blocks.len(), 16);
    assert!(header.double_buffered);
    assert!(parse_header(&segment(&data), 0, 1).is_err());
    assert!(parse_header(&segment(&data), 1, 0).is_err());
    data[24..28].copy_from_slice(&64u32.to_le_bytes());
    assert!(parse_header(&segment(&data), 1, 1).is_err());
    data[24..28].copy_from_slice(&100u32.to_le_bytes());
    assert!(parse_header(&segment(&data), 1, 1).is_err());
    Ok(())
}

#[test]
fn inverse_bind_expansion_matches_engine_store_offsets() -> std::io::Result<()> {
    let header = lycoris_formats::physique::Header {
        block_count: 0,
        bone_nodes: vec![0],
        inverse_bind: vec![[1., 2., 3., 4., 5., 6., 7., 8., 9., 10., 11., 12.]],
        double_buffered: false,
        blocks: &[],
    };
    assert_eq!(
        header.inverse_bind_rows(0)?,
        [
            [1., 4., 7., 10.],
            [2., 5., 8., 11.],
            [3., 6., 9., 12.],
            [0., 0., 0., 1.],
        ]
    );
    Ok(())
}

// IDOM modifier records: morph, reflection and RGBA.

use lycoris_formats::physique::{ModifierLimits, parse_morph, parse_reflect, parse_rgba};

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
fn rgba_reads_halfword_counts_a_quad_and_a_mask_at_0x20() -> std::io::Result<()> {
    let limits = ModifierLimits::default();
    let mut payload = vec![0u8; 0x70];
    put(&mut payload, 0x00, &5i16.to_le_bytes());
    put(&mut payload, 0x02, &5i16.to_le_bytes());
    put_u32(&mut payload, 0x04, 0x30);
    for lane in 0..4 {
        put_f32(&mut payload, 0x08 + lane * 4, 1.0);
    }
    put_u32(&mut payload, 0x18, 0x0bad_f00d);
    put_u32(&mut payload, 0x30, 2);
    put_u32(&mut payload, 0x38, 0x20);
    let data = idom(&payload);
    let rgba = parse_rgba(&segment(&data), limits)?;
    assert_eq!(rgba.selection.count, 5);
    assert!(rgba.selection.dense());
    assert_eq!(rgba.initial, [1.0; 4]);
    // The engine's own inactive state: all four components exactly 1.0.
    assert!(rgba.neutral());
    assert_eq!(rgba.unknown_18, [0x0bad_f00d, 0]);
    assert_eq!(rgba.list_offset, 0x30);
    assert_eq!(rgba.selection.mask_words().len(), 1);
    // Five covered records need five blocks; the payload holds one.
    assert!(rgba.blocks(limits).is_err());
    put(&mut payload, 0x00, &1i16.to_le_bytes());
    put(&mut payload, 0x02, &1i16.to_le_bytes());
    put_f32(&mut payload, 0x14, 0.5);
    let data = idom(&payload);
    let rgba = parse_rgba(&segment(&data), limits)?;
    assert!(!rgba.neutral());
    assert_eq!(rgba.initial, [1.0, 1.0, 1.0, 0.5]);
    let blocks = rgba.blocks(limits)?;
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].count, 2);
    assert_eq!(blocks[0].payload.len(), 0x10);

    for at in [0x00usize, 0x02] {
        let mut broken = payload.clone();
        put(&mut broken, at, &(-1i16).to_le_bytes());
        assert!(parse_rgba(&segment(&idom(&broken)), limits).is_err());
    }
    assert!(
        parse_rgba(
            &segment(&data),
            ModifierLimits {
                records: 0,
                ..limits
            }
        )
        .is_err()
    );
    assert!(parse_rgba(&segment(&data[..16 + 0x20]), limits).is_err());
    Ok(())
}

/// The four IDOM kinds are told apart by the FSS node type and nothing else, so
/// a morph payload read as a reflect record must not quietly succeed with the
/// wrong numbers.
#[test]
fn the_node_type_and_not_the_payload_picks_the_layout() -> std::io::Result<()> {
    use lycoris_formats::model;
    let limits = ModifierLimits::default();
    let data = idom(&morph_payload());
    let segment = segment(&data);
    let morph = model::parse_modifier(lycoris_formats::physique::NODE_MORPH, &segment, limits)?;
    assert_eq!(morph.kind(), "morph");
    assert_eq!(morph.node_type(), lycoris_formats::physique::NODE_MORPH);
    let reflect = model::parse_modifier(lycoris_formats::physique::NODE_REFLECT, &segment, limits)?;
    let model::Modifier::Reflect(reflect) = reflect else {
        return Err(std::io::Error::other("expected a reflect modifier"));
    };
    // The morph header's id lands where reflect keeps its record count.
    assert_eq!(reflect.selection.count, 7);
    assert!(model::parse_modifier(0x09, &segment, limits).is_err());
    Ok(())
}

#[test]
fn modifier_nodes_pair_with_the_parent_mesh_segment() -> std::io::Result<()> {
    use lycoris_formats::{chain, model, physique, ssf};
    const NODE: usize = 0x90;
    let mut nodes = vec![0u8; NODE * 3];
    for (index, (parent, node_type)) in [
        (0u32, 1u8),
        (0, physique::NODE_MORPH),
        (0, physique::NODE_RGBA),
    ]
    .into_iter()
    .enumerate()
    {
        let at = index * NODE;
        put(&mut nodes, at, &(NODE as u16).to_le_bytes());
        put_u32(&mut nodes, at + 4, parent);
        if let Some(byte) = nodes.get_mut(at + 15) {
            *byte = node_type;
        }
    }
    // Node 0 is the mesh, node 1 the morph and node 2 the RGBA modifier; the
    // segment offsets are filled in once the chain is laid out.
    let mut fss = Vec::new();
    fss.extend_from_slice(&2u32.to_le_bytes());
    fss.extend_from_slice(&0u32.to_le_bytes()); // flags: no names
    fss.extend_from_slice(&3u32.to_le_bytes()); // node count
    fss.extend_from_slice(&3u32.to_le_bytes()); // opcode 3: the node records
    let nodes_at = fss.len();
    fss.extend_from_slice(&nodes);
    fss.extend_from_slice(&1u32.to_le_bytes()); // opcode 1 ends the stream
    let fss_length = fss.len() + 16;
    let fps_length = 16 + 0x20;
    let morph = idom(&morph_payload());
    let mut rgba_payload = vec![0u8; 0x40];
    put(&mut rgba_payload, 0x00, &1i16.to_le_bytes());
    put(&mut rgba_payload, 0x02, &1i16.to_le_bytes());
    put_u32(&mut rgba_payload, 0x04, 0x30);
    for lane in 0..4 {
        put_f32(&mut rgba_payload, 0x08 + lane * 4, 1.0);
    }
    put_u32(&mut rgba_payload, 0x30, 0);
    put_u32(&mut rgba_payload, 0x38, 0x10);
    let offsets = [
        0u32,
        fss_length as u32,
        (fss_length + fps_length) as u32,
        (fss_length + fps_length + morph.len()) as u32,
    ];
    put_u32(&mut fss, nodes_at + 8, offsets[1]); // mesh -> FPS
    put_u32(&mut fss, nodes_at + NODE + 8, offsets[2]); // morph -> its IDOM
    put_u32(&mut fss, nodes_at + NODE * 2 + 8, offsets[3]); // RGBA -> its IDOM
    let mut package = chunk(b"FSS\0", &fss, true);
    package.extend_from_slice(&chunk(b"FPS\0", &[0u8; 0x20], true));
    let mut linked = morph.clone();
    put_u32(&mut linked, 12, morph.len() as u32);
    package.extend_from_slice(&linked);
    package.extend_from_slice(&idom(&rgba_payload));
    let segments = chain::segments(&package, 64)?;
    assert_eq!(segments.len(), 4);
    let tree = ssf::parse(&segments[0], 64, 64)?;
    let discovered = model::modifier_nodes(&tree)?;
    assert_eq!(discovered.len(), 2);
    assert_eq!(discovered[0].node, 1);
    assert_eq!(discovered[0].node_type, physique::NODE_MORPH);
    assert_eq!(discovered[0].mesh_node, Some(0));
    assert_eq!(discovered[0].mesh_segment_offset, Some(offsets[1]));
    assert_eq!(discovered[1].node_type, physique::NODE_RGBA);
    let attached = model::modifiers(&tree, &segments, ModifierLimits::default())?;
    assert_eq!(attached.len(), 2);
    assert_eq!(attached[0].segment, 2);
    assert_eq!(attached[0].mesh_segment, Some(1));
    assert_eq!(attached[0].modifier.kind(), "morph");
    assert_eq!(attached[1].modifier.kind(), "rgba");
    // A modifier naming an offset no segment starts at fails the strict call.
    put_u32(&mut fss, nodes_at + NODE + 8, 0xbeef);
    let mut broken = chunk(b"FSS\0", &fss, true);
    broken.extend_from_slice(&package[fss_length..]);
    let segments = chain::segments(&broken, 64)?;
    let tree = ssf::parse(&segments[0], 64, 64)?;
    assert!(model::modifiers(&tree, &segments, ModifierLimits::default()).is_err());
    Ok(())
}

/// Real-asset coverage. Skips with a printed reason when `LYCORIS_GAME_PATH` is
/// unset; no game bytes are copied into the repository and there is no default
/// source. Ridley's face is the model-tools audit's morph example: the morph
/// ids that drive facial expression during events live on it.
#[test]
fn ridley_face_carries_addressable_morph_targets() -> std::io::Result<()> {
    use lycoris_formats::{
        chain, model, physique,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf,
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let address = "1209#0.1/1~0"
        .parse()
        .map_err(|error: std::io::Error| error)?;
    let package = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize).read(&address)?;
    let segments = chain::segments(&package, 4096)?;
    let limits = ModifierLimits::default();
    let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
    let mut ids = Vec::new();
    let mut blocks = 0usize;
    let mut deltas = 0usize;
    for fss in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(fss, 65536, 65536)?;
        for attached in model::modifiers(&tree, &segments, limits)? {
            *kinds.entry(attached.modifier.kind()).or_insert(0) += 1;
            // Every modifier hangs off a mesh node whose segment is an FPS.
            let mesh = attached
                .mesh_segment
                .and_then(|index| segments.get(index))
                .ok_or_else(|| std::io::Error::other("modifier without a mesh segment"))?;
            assert_eq!(mesh.magic, *b"FPS\0");
            if let model::Modifier::Morph(target) = &attached.modifier {
                ids.push(target.id);
                // The engine's weight scale, uniform across the corpus.
                assert_eq!(target.low, 0.0);
                assert_eq!(target.high, 100.0);
                assert_eq!(target.clamp_weight(1000.0), 100.0);
                let selected = target.selection.selected()?;
                let walked = target.blocks(limits)?;
                assert_eq!(walked.len(), selected.len());
                for (block, &submesh) in walked.iter().zip(&selected) {
                    // The block's own +0x04 repeats the submesh the mask implies.
                    assert_eq!(block.index as usize, submesh);
                    deltas += block.morph_deltas(limits.entries)?.len();
                }
                blocks += walked.len();
            }
        }
    }
    ids.sort_unstable();
    println!("1209#0.1/1~0 modifiers: {kinds:?}");
    println!("1209#0.1/1~0 morph ids: {ids:?}, {blocks} blocks, {deltas} deltas");
    assert!(
        kinds.get("physique").copied().unwrap_or_default() > 0,
        "expected a physique modifier, saw {kinds:?}"
    );

    assert_eq!(ids, (0..15u32).collect::<Vec<_>>(), "morph ids {ids:?}");
    assert!(blocks > 0 && deltas > 0);
    assert_eq!(physique::NODE_MORPH, 0x41);
    source.validate_revision(&revision)?;
    Ok(())
}

/// Real-asset coverage for the reflect modifier, which the audit records as the
/// reason a file-driven renderer paints Fire Cell's additive submeshes as a flat
/// wash: the records it names ship with entirely zero UV packets, because the
/// engine generates their texture coordinates every frame. Skips with a printed
/// reason when `LYCORIS_GAME_PATH` is unset.
#[test]
fn fire_cell_reflect_modifier_names_the_records_with_generated_uvs() -> std::io::Result<()> {
    use lycoris_formats::{
        chain, model,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf,
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let address = "1657#0.1/1~0"
        .parse()
        .map_err(|error: std::io::Error| error)?;
    let package = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize).read(&address)?;
    let segments = chain::segments(&package, 4096)?;
    let limits = ModifierLimits::default();
    let mut rows = Vec::new();
    let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
    for fss in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(fss, 65536, 65536)?;
        for attached in model::modifiers(&tree, &segments, limits)? {
            *kinds.entry(attached.modifier.kind()).or_insert(0) += 1;
            let model::Modifier::Reflect(reflect) = &attached.modifier else {
                continue;
            };
            let covered = reflect.selection.selected()?;
            // One block per covered record, walked by each block's own size.
            let blocks = reflect.blocks(limits)?;
            assert_eq!(blocks.len(), covered.len());
            assert!(!covered.is_empty(), "a reflect modifier covering nothing");
            // Two index bytes per entry, padded to the block's 16-byte size:
            // 39 entries occupy 78 of an 80-byte payload.
            for block in &blocks {
                let entries = usize::try_from(block.count).map_err(std::io::Error::other)?;
                assert!(block.payload.len() >= entries * 2);
                assert!(block.size.is_multiple_of(16));
            }
            rows.push((
                attached.node.node,
                reflect.selection.count,
                covered.len(),
                blocks.iter().map(|block| block.count).sum::<u32>(),
            ));
        }
    }
    println!("1657#0.1/1~0 modifiers: {kinds:?}");
    println!("1657#0.1/1~0 reflect (node, records, covered, entries): {rows:?}");
    // One reflect modifier, covering the six additive submeshes the audit names
    // as the ones whose UV packets are entirely zero in the archive.
    assert_eq!(rows.len(), 1, "Fire Cell reflect modifiers: {kinds:?}");
    assert_eq!(rows[0].2, 6, "covered records {rows:?}");
    assert!(rows[0].1 >= rows[0].2);
    source.validate_revision(&revision)?;
    Ok(())
}
