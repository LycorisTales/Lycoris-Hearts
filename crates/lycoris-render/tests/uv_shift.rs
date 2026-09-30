use lycoris_assets::material_animation::SPECIAL_UV_SHIFT;
use lycoris_render::uv_shift::{ShiftPair, UV_SHIFT_SHADER, UvShift, eye_lanes};

#[test]
fn the_lanes_are_published_only_under_the_special_texture_bit() {
    let lanes = [0.25, -0.5, 1.0, 2.0];
    assert_eq!(UvShift::published(0, lanes), None);
    assert_eq!(UvShift::published(SPECIAL_UV_SHIFT ^ 0xFFFF, lanes), None);
    assert_eq!(
        UvShift::published(SPECIAL_UV_SHIFT, lanes).map(|published| published.lanes()),
        Some(lanes)
    );
    // The bit really is 4 - the same constant lycoris-assets already uses for
    // `MaterialAnimationState::published_uv_shift`.
    assert_eq!(SPECIAL_UV_SHIFT, 4);
}

#[test]
fn the_four_lanes_are_two_parameter_pairs() {
    let shift = UvShift::new([1.0, 2.0, 3.0, 4.0]);
    assert_eq!(shift.pair(ShiftPair::First), [1.0, 2.0]);
    assert_eq!(shift.pair(ShiftPair::Second), [3.0, 4.0]);
    assert_eq!(ShiftPair::First.lanes(), [0, 1]);
    assert_eq!(ShiftPair::Second.lanes(), [2, 3]);
}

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

/// The translation is a plain per-vertex addition in `u` then `v` order, with
/// no clamp, wrap or scale. A pair of exact zeroes changes nothing and is
/// skipped; a NaN lane is **not** treated as identity.
#[test]
fn applying_a_pair_translates_every_uv() {
    let shift = UvShift::new([0.25, -0.125, 0.0, 0.0]);
    let mut uvs = [[0.0, 0.0], [1.0, 1.0], [-0.5, 2.0]];
    shift.apply(ShiftPair::First, &mut uvs);
    assert_eq!(uvs, [[0.25, -0.125], [1.25, 0.875], [-0.25, 1.875]]);

    // The second pair of this object is identity, so it is a no-op.
    let before = uvs;
    shift.apply(ShiftPair::Second, &mut uvs);
    assert_eq!(uvs, before);
    assert!(shift.is_identity(ShiftPair::Second));
    assert!(!shift.is_identity(ShiftPair::First));

    // -0.0 is identity; NaN is not.
    assert!(UvShift::new([-0.0, 0.0, 0.0, 0.0]).is_identity(ShiftPair::First));
    assert!(!UvShift::new([f32::NAN, 0.0, 0.0, 0.0]).is_identity(ShiftPair::First));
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

/// Only records whose shader selector is `_$Vu1UVShiftShader` consume a pair.
#[test]
fn only_the_uv_shift_shader_consumes_a_pair() {
    assert_eq!(UV_SHIFT_SHADER, 48);
    assert!(UvShift::applies_to_selector(48));
    for other in [0, 1, 2, 47, 49, -1] {
        assert!(!UvShift::applies_to_selector(other), "selector {other}");
    }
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
/// whose selector is not `_$Vu1UVShiftShader` consumes no pair at all.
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

#[test]
fn the_special_texture_word_is_read_where_the_engine_reads_it() {
    let mut segment = vec![0u8; 0x80];
    assert_eq!(lycoris_render::uv_shift::special_texture_flags(&segment), 0);
    segment[0x64] = 0x04;
    assert_eq!(
        lycoris_render::uv_shift::special_texture_flags(&segment),
        SPECIAL_UV_SHIFT
    );
    // A segment too short to hold it answers "no UV shift" rather than reading
    // past its end.
    assert_eq!(
        lycoris_render::uv_shift::special_texture_flags(&[0u8; 4]),
        0
    );
}

/// The native dispatcher reaches later lanes and stops at the first zero.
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
