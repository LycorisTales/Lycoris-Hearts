use lycoris_render::uv_shift::{ShiftPair, UV_SHIFT_SHADER, UvShift, eye_lanes};

#[test]
fn the_eye_overwrites_the_first_pair_and_leaves_the_second() {
    let animated = UvShift::new([0.1, 0.2, 0.3, 0.4]);
    let combined = animated.with_eye([-0.75, 0.5]);
    assert_eq!(combined.lanes(), [-0.75, 0.5, 0.3, 0.4]);
    assert_eq!(
        combined.pair(ShiftPair::Second),
        animated.pair(ShiftPair::Second)
    );
    // An object nothing else drives keeps two zero lanes.
    assert_eq!(eye_lanes([-0.75, 0.5]), [-0.75, 0.5, 0.0, 0.0]);
}

/// A model's UV-shift submeshes are spans of one shared vertex block, so the
/// translation must be span-scoped: a whole-buffer add would move vertices
/// belonging to records with a different shader selector.
#[test]
fn a_span_translation_leaves_its_neighbours_alone() {
    let shift = UvShift::new([1.0, 0.0, 0.0, 0.0]);
    let mut uvs = [[0.0, 0.0]; 6];
    let moved = shift.apply_span(ShiftPair::First, &mut uvs, 2, 2);
    assert_eq!(moved, 2);
    assert_eq!(
        uvs,
        [
            [0.0, 0.0],
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0]
        ]
    );
    // A span past the end translates what exists and says how much.
    let moved = shift.apply_span(ShiftPair::First, &mut uvs, 5, 10);
    assert_eq!(moved, 1);
    assert_eq!(uvs[5], [1.0, 0.0]);
    // A start past the end moves nothing rather than panicking.
    assert_eq!(shift.apply_span(ShiftPair::First, &mut uvs, 99, 4), 0);
    // An identity pair reports zero without touching the buffer.
    let identity = UvShift::default();
    assert_eq!(identity.apply_span(ShiftPair::First, &mut uvs, 0, 6), 0);
}

// ---------------------------------------------------------------------------
// The record's own selector and parameter quad
// ---------------------------------------------------------------------------

/// One `UNPACK V4-32` packet: the command word then `count` quads of four
/// 32-bit lanes, at VU address `address`.
fn unpack_v4_32(address: u16, quads: &[[u32; 4]]) -> Vec<u8> {
    let mut out = Vec::new();
    let command = 0x6cu32; // 0x60 | (V4 << 2) | 32-bit
    let word = (command << 24) | ((quads.len() as u32) << 16) | u32::from(address);
    out.extend_from_slice(&word.to_le_bytes());
    for quad in quads {
        for lane in quad {
            out.extend_from_slice(&lane.to_le_bytes());
        }
    }
    out
}

/// A record whose batch header sits at address 0 with `selector` in quad 5
/// lane x and `parameter_address` in quad 4 lane x, followed by the shader's
/// own parameter packet whose quad 0 lane x is `slot`.
fn record(selector: u32, parameter_address: u16, slot: u32) -> Vec<u8> {
    let mut header = [[0u32; 4]; 6];
    header[4][0] = u32::from(parameter_address);
    header[5][0] = selector;
    let mut out = unpack_v4_32(0, &header);
    out.extend_from_slice(&unpack_v4_32(parameter_address, &[[slot, 0, 0, 0]]));
    // A terminator that is not an UNPACK, so the walk stops.
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

/// The selector is VU quad 5 lane x of the batch-header UNPACK, and a record
/// whose selector is not the UV-shift shader consumes no pair at all.
#[test]
fn a_records_selector_decides_whether_it_consumes_a_pair() -> std::io::Result<()> {
    let shifted = record(UV_SHIFT_SHADER as u32, 189, 0);
    assert_eq!(
        lycoris_render::uv_shift::record_shader_selector(&shifted, 0)?,
        UV_SHIFT_SHADER
    );
    assert_eq!(
        lycoris_render::uv_shift::record_shift_pair(&shifted, 0)?,
        Some(ShiftPair::First)
    );
    let plain = record(0, 189, 1);
    assert_eq!(
        lycoris_render::uv_shift::record_shader_selector(&plain, 0)?,
        0
    );
    assert_eq!(
        lycoris_render::uv_shift::record_shift_pair(&plain, 0)?,
        None
    );
    Ok(())
}

/// The dispatch entry loads the slot from the x lane of the shader-parameter
/// quad the record's own header quad 4 lane x addresses (micro `0x4B9`), and
/// the shader indexes whole quads from `0x260`, so its low bit picks the pair.
#[test]
fn the_parameter_quads_low_bit_picks_the_pair() -> std::io::Result<()> {
    for (slot, expected) in [
        (0u32, ShiftPair::First),
        (1, ShiftPair::Second),
        (2, ShiftPair::First),
        (3, ShiftPair::Second),
    ] {
        let bytes = record(UV_SHIFT_SHADER as u32, 200, slot);
        assert_eq!(
            lycoris_render::uv_shift::record_shift_pair(&bytes, 0)?,
            Some(expected),
            "slot {slot}"
        );
    }
    // A record with no parameter block reads what an unwritten `vi02` gives.
    let mut header = [[0u32; 4]; 6];
    header[4][0] = 999;
    header[5][0] = UV_SHIFT_SHADER as u32;
    let mut orphan = unpack_v4_32(0, &header);
    orphan.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        lycoris_render::uv_shift::record_shift_pair(&orphan, 0)?,
        Some(ShiftPair::First)
    );
    Ok(())
}

/// The dispatcher reaches later lanes and stops at the first zero.
#[test]
fn shader_chain_reaches_uv_shift_after_vif_state_and_padding() -> std::io::Result<()> {
    let mut header = [[0u32; 4]; 7];
    header[4] = [0, 77, 90, 91];
    header[5] = [8, 4, 48, 48];
    let mut bytes = unpack_v4_32(0, &header);
    bytes.extend_from_slice(&[0; 16]);
    bytes.extend_from_slice(&0x01000101u32.to_le_bytes());
    bytes.extend_from_slice(&unpack_v4_32(
        89,
        &[[9, 0, 0, 0], [0, 0, 0, 0], [1, 0, 0, 0]],
    ));
    assert_eq!(
        lycoris_render::uv_shift::record_shift_pairs(&bytes, 0)?,
        [None, None, Some(ShiftPair::First), Some(ShiftPair::Second)]
    );
    header[5][1] = 0;
    bytes[..116].copy_from_slice(&unpack_v4_32(0, &header));
    assert_eq!(
        lycoris_render::uv_shift::record_shift_pairs(&bytes, 0)?,
        [None; 4]
    );
    Ok(())
}

/// A batch header with `chain` in quad 5 and `parameters` in quad 4.
fn chained(chain: [u32; 4], parameters: [u32; 4]) -> Vec<u8> {
    let mut header = [[0u32; 4]; 7];
    header[4] = parameters;
    header[5] = chain;
    let mut out = unpack_v4_32(0, &header);
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

/// One `UNPACK V2-16` packet of signed pairs at VU address `address`.
fn unpack_v2_16(address: u16, pairs: &[[i16; 2]]) -> Vec<u8> {
    let command = 0x65u32; // 0x60 | (V2 << 2) | 16-bit
    let word = (command << 24) | ((pairs.len() as u32) << 16) | u32::from(address);
    let mut out = word.to_le_bytes().to_vec();
    for pair in pairs {
        for lane in pair {
            out.extend_from_slice(&lane.to_le_bytes());
        }
    }
    out
}

/// The chain runs once more through the second-pass table after the kick,
/// where the decompress, skinning and UV-shift shaders do nothing. The second
/// pass is the first lane with a second-pass entry, and a zero ends the chain.
#[test]
fn second_pass_shader_is_the_first_lane_with_a_second_pass_entry() -> std::io::Result<()> {
    let parameters = [101, 102, 103, 104];
    for (chain, expected) in [
        ([4, 16, 0, 0], Some((16, 102))),
        ([8, 4, 16, 0], Some((16, 103))),
        ([8, 4, 28, 0], Some((28, 103))),
        ([8, 4, 22, 0], Some((22, 103))),
        ([22, 48, 44, 0], Some((22, 101))),
        ([16, 48, 0, 0], Some((16, 101))),
        ([8, 4, 18, 0], Some((18, 103))),
        ([18, 0, 0, 0], Some((18, 101))),
        ([8, 4, 0, 0], None),
        ([8, 4, 48, 0], None),
        ([8, 0, 16, 0], None),
    ] {
        let bytes = chained(chain, parameters);
        assert_eq!(
            lycoris_render::uv_shift::record_second_pass_shader(&bytes, 0)?,
            expected,
            "chain {chain:?}"
        );
    }
    Ok(())
}

/// The second-UV shader copies one pair per vertex from the quads its own
/// quad-4 lane addresses, converted as stored UVs are.
#[test]
fn the_second_uv_block_starts_at_the_shaders_parameter_address() -> std::io::Result<()> {
    let mut header = [[0u32; 4]; 7];
    header[4] = [0, 0, 9, 0];
    header[5] = [8, 4, 18, 0];
    let mut bytes = unpack_v4_32(0, &header);
    let block = unpack_v2_16(8, &[[7, 7], [4096, 2048], [-1024, 8192], [0, 1]]);
    bytes.extend_from_slice(&block);
    bytes.extend_from_slice(&0u32.to_le_bytes());
    let shader = lycoris_render::uv_shift::record_second_pass_shader(&bytes, 0)?;
    assert_eq!(shader, Some((18, 9)));
    assert_eq!(
        lycoris_render::uv_shift::record_second_uv_block(&bytes, 0, 9, 3)?,
        Some(vec![[1.0, 0.5], [-0.25, 2.0], [0.0, 1.0 / 4096.0]])
    );
    // A block shorter than the record's vertices, or none at the address,
    // gives nothing to draw.
    assert_eq!(
        lycoris_render::uv_shift::record_second_uv_block(&bytes, 0, 9, 4)?,
        None
    );
    assert_eq!(
        lycoris_render::uv_shift::record_second_uv_block(&bytes, 0, 40, 3)?,
        None
    );
    Ok(())
}
