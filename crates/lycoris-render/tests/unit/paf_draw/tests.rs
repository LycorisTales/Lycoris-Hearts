use super::*;

/// One `PAF1` with a single primitive: a frame at `t = 0` that sets the
/// position, the source uv, the size and one colour, so the drawer's whole
/// path runs without the disc.
fn one_primitive_paf() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"PAF1");
    bytes.extend_from_slice(&0u16.to_le_bytes()); // +0x04 attribute
    bytes.extend_from_slice(&0u16.to_le_bytes()); // +0x06
    bytes.extend_from_slice(&10u16.to_le_bytes()); // +0x08 duration
    bytes.extend_from_slice(&1u16.to_le_bytes()); // +0x0A primitive count
    // +0x0C: words from +0x10 to the last block. One block only.
    let block_words = 0u32;
    bytes.extend_from_slice(&block_words.to_le_bytes());
    // The block: timestamp 0, one record, back 0, forward 0.
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    // The record: primitive 0, unknown 0, mask.
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    // Slots 2 (position), 3 (source uv), 5 (size) and 7 (one colour), all
    // absolute (`1`).
    let mask: u32 = (1 << (2 * 2)) | (1 << (2 * 3)) | (1 << (2 * 5)) | (1 << (2 * 7));
    bytes.extend_from_slice(&mask.to_le_bytes());
    // Operands in ascending slot order.
    bytes.extend_from_slice(&20i16.to_le_bytes()); // position x
    bytes.extend_from_slice(&30i16.to_le_bytes()); // position y
    bytes.extend_from_slice(&0u16.to_le_bytes()); // uv u
    bytes.extend_from_slice(&0u16.to_le_bytes()); // uv v
    bytes.extend_from_slice(&8u16.to_le_bytes()); // size w
    bytes.extend_from_slice(&8u16.to_le_bytes()); // size h
    bytes.extend_from_slice(&0x8080_8080u32.to_le_bytes()); // colour
    bytes
}

fn parse() -> paf::Paf {
    match paf::Paf::parse(&one_primitive_paf(), 0, &paf::Limits::default()) {
        Ok(paf) => paf,
        Err(error) => unreachable!("the synthetic PAF parses: {error}"),
    }
}

fn items(draw: &SequenceDraw<'_>) -> SequenceItems {
    match sequence_items(draw, None, 0) {
        Ok(items) => items,
        Err(error) => unreachable!("the synthetic sequence draws: {error}"),
    }
}

#[test]
fn a_sequence_places_its_primitive_at_the_offset() {
    let paf = parse();
    let draw = SequenceDraw {
        paf: &paf,
        clock: 0.0,
        offset: [100, -50],
        seed: paf::CURSOR_SEED_ATTRIBUTE,
        priority: 55,
        colour: None,
        scale: None,
        translate: [0, 0],
    };
    let out = items(&draw);
    assert_eq!(out.items.len(), 1);
    assert_eq!(out.untextured, 1, "no page was supplied");
    // `plane_sprite`: the box is position - origin, and the offset is
    // added by the absolute position command.
    assert_eq!(out.items[0].rect, [120.0, -20.0, 8.0, 8.0]);
}

#[test]
fn the_owner_colour_override_reaches_every_corner() {
    let paf = parse();
    let draw = SequenceDraw {
        paf: &paf,
        clock: 0.0,
        offset: [0, 0],
        seed: paf::CURSOR_SEED_ATTRIBUTE,
        priority: 55,
        colour: Some(0x4080_8080),
        scale: None,
        translate: [0, 0],
    };
    let out = items(&draw);
    assert_eq!(out.items[0].corners, [0x4080_8080; 4]);
}

#[test]
fn a_per_slot_corner_override_replaces_the_frames_own() {
    let paf = parse();
    let draw = SequenceDraw {
        paf: &paf,
        clock: 0.0,
        offset: [0, 0],
        seed: paf::CURSOR_SEED_ATTRIBUTE,
        priority: 55,
        colour: None,
        scale: None,
        translate: [0, 0],
    };
    let ramp = [0x8080_8080, 0x1480_8080, 0x8080_8080, 0x1480_8080];
    let over = PrimitiveOverride {
        corner_colours: Some(ramp),
        scale: Some([0.281_25, 1.0]),
        ..Default::default()
    };
    let Ok(out) = sequence_items_with(&draw, None, 0, &[over]) else {
        unreachable!("the synthetic sequence draws");
    };
    assert_eq!(out.items[0].corners, ramp);
    // The 8-texel box across at 0.28125 truncates to 2; down is unchanged,
    // exactly as `Run` writes only `sprite[1] + 0x24`.
    assert_eq!(
        out.items[0].rect,
        [20.0, 30.0, 2.0, 8.0],
        "the underline is narrowed and not shortened"
    );
}

#[test]
fn a_per_slot_page_override_samples_its_own_upload() {
    let paf = parse();
    let draw = SequenceDraw {
        paf: &paf,
        clock: 0.0,
        offset: [0, 0],
        seed: paf::CURSOR_SEED_ATTRIBUTE,
        priority: 55,
        colour: None,
        scale: None,
        translate: [0, 0],
    };
    let feather = PageRef {
        key: TextureKey {
            id: 0x0501,
            revision: 1,
        },
        dimensions: [256, 256],
    };
    let underline = PageRef {
        key: TextureKey {
            id: 0x0B01,
            revision: 1,
        },
        dimensions: [256, 256],
    };
    let over = PrimitiveOverride {
        page: Some(underline),
        ..Default::default()
    };
    let Ok(out) = sequence_items_with(&draw, Some(feather), 0, &[over]) else {
        unreachable!("the synthetic sequence draws");
    };
    assert_eq!(out.untextured, 0);
    let Some(texture) = out.items[0].texture else {
        unreachable!("the primitive is textured");
    };
    assert_eq!(
        texture.key, underline.key,
        "the slot's own page wins over the sequence's"
    );
    // With no override the same slot takes the sequence's page.
    let Ok(plain) = sequence_items_with(&draw, Some(feather), 0, &[]) else {
        unreachable!("the synthetic sequence draws");
    };
    let Some(texture) = plain.items[0].texture else {
        unreachable!("the primitive is textured");
    };
    assert_eq!(texture.key, feather.key);
}

#[test]
fn the_scale_and_the_jitter_move_the_quad() {
    let paf = parse();
    let draw = SequenceDraw {
        paf: &paf,
        clock: 0.0,
        offset: [0, 0],
        seed: paf::CURSOR_SEED_ATTRIBUTE,
        priority: 64,
        colour: None,
        scale: Some(2.0),
        translate: [3, -4],
    };
    let out = items(&draw);
    assert_eq!(
        out.items[0].rect,
        [23.0, 26.0, 16.0, 16.0],
        "a 2.0 scale doubles the 8-texel box and the jitter translates it"
    );
}

/// A hidden seed keeps everything off screen and says so.
#[test]
fn a_hidden_seed_draws_nothing() {
    let paf = parse();
    let draw = SequenceDraw {
        paf: &paf,
        clock: 0.0,
        offset: [0, 0],
        seed: paf::ATTRIBUTE_HIDDEN,
        priority: 55,
        colour: None,
        scale: None,
        translate: [0, 0],
    };
    let out = items(&draw);
    assert!(out.items.is_empty());
    assert_eq!(out.hidden, 1);
}

#[test]
fn the_phase_wraps_at_the_duration() {
    let paf = parse();
    let draw = SequenceDraw {
        paf: &paf,
        clock: 23.0,
        offset: [0, 0],
        seed: paf::CURSOR_SEED_ATTRIBUTE,
        priority: 55,
        colour: None,
        scale: None,
        translate: [0, 0],
    };
    assert!((draw.phase() - 3.0).abs() < 1e-5);
}
