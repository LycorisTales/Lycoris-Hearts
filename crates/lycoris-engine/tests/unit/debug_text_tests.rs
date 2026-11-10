use super::*;
use crate::message::text_pool::{DEBUG_TEXT_ID, TextPool};

#[test]
fn a_print_with_no_text_slot_makes_no_line() {
    // Command_8f sub-mode 0 prints through TextOutforSJIS (USA2D95C8), whose
    // TextOut (2B9E8C) answers -1 with every slot taken (2B9A08..2B9A14), as
    // the world asks the shared pool before printing.
    let mut pool = TextPool::new();
    for _ in 1..=0xFF {
        assert!(pool.text_out(DEBUG_TEXT_ID) > 0);
    }
    let mut state = DebugTextState::default();
    let output = Output::Literal {
        bytes: b"A".to_vec(),
    };
    if pool.text_out(DEBUG_TEXT_ID) >= 0 {
        state.output(1, &output, None);
    } else {
        state.refuse();
    }
    assert!(state.lines().is_empty());
    assert_eq!(state.refused, 1);
    assert_eq!(state.id, Some(TEXT_ID));
    // Sub-mode 7 (2D9624): ClearByID(0xFA) frees them all.
    pool.clear_by_id(i32::from(DEBUG_TEXT_ID));
    assert!(pool.text_out(DEBUG_TEXT_ID) > 0);
    state.output(2, &output, None);
    assert_eq!(state.lines().len(), 1);
}

#[test]
fn a_printed_line_takes_its_glyph_cells_and_a_full_pool_drops_glyphs_without_refusing() {
    use crate::message::text_pool::{CELL_COUNT, convert_sjis, glyph_key};
    // Two full-width letters (SJIS 82 60, 82 61) as the world converts them
    // (ConvetStringFromSJIS USA2B9C30) before TextOutforSJIS 2B9E30.
    let bytes = vec![0x82, 0x60, 0x82, 0x61];
    let lookup = |code: u16| match code {
        0x6082 => Some(0x0021),
        0x6182 => Some(0x0022),
        _ => None,
    };
    let tokens = convert_sjis(&bytes, lookup);
    let output = Output::Literal {
        bytes: bytes.clone(),
    };

    // A free pool: one slot and one cell per glyph (speed 0, 2B9BC8..2B9BEC).
    let mut pool = TextPool::new();
    let (slot, dropped) = pool.text_out_sjis(DEBUG_TEXT_ID, OUTPUT_FONT_PAGE, &tokens);
    assert!(slot > 0);
    assert!(dropped.is_empty());
    assert_eq!(pool.held_cells(), 2);

    // Every cell held by another message: the slot is still made (the line
    // prints), each glyph finds no cell and has no sprite (2B9408).
    let mut pool = TextPool::new();
    for key in 0..CELL_COUNT as u16 {
        pool.put_glyph(0x30, glyph_key(0x1000 + key, 1));
    }
    let (slot, dropped) = pool.text_out_sjis(DEBUG_TEXT_ID, OUTPUT_FONT_PAGE, &tokens);
    assert!(slot > 0);
    assert_eq!(dropped, vec![0, 1]);
    let mut state = DebugTextState::default();
    state.output_pooled(1, &output, None, dropped);
    assert_eq!(state.lines().len(), 1);
    assert_eq!(state.lines()[0].dropped_glyphs, vec![0, 1]);
    assert_eq!(state.refused, 0);
}
