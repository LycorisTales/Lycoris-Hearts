use super::*;

#[test]
fn text_out_has_255_slots_and_answers_minus_one_when_full() {
    // `get_slot`: slots 1..0xFF, then -1.
    let mut pool = TextPool::new();
    for expected in 1..=0xFF {
        assert_eq!(pool.text_out(TALK_TEXT_ID), expected);
    }
    assert_eq!(pool.text_out(TALK_TEXT_ID), -1);
    // `clear(n)` frees one slot, and the next `text_out` takes it.
    pool.clear(0x80);
    assert_eq!(pool.text_out(7), 0x80);
    // `clear_by_id`: only slots with that id.
    pool.clear_by_id(7);
    assert!(!pool.slot_live(0x80));
    assert_eq!(pool.live_slots(), 0xFE);
    // `clear(n <= 0)` frees 1..0xFF; `clear(0x100)` does nothing.
    pool.clear(0x100);
    assert_eq!(pool.live_slots(), 0xFE);
    pool.clear(0);
    assert_eq!(pool.live_slots(), 0);
    // `get_slot(n > 0)` takes slot n; 0x100 is no slot.
    assert_eq!(pool.get_slot(5, 1), 5);
    assert_eq!(pool.get_slot(0x100, 1), -1);
}

#[test]
fn the_193rd_distinct_glyph_finds_no_cell_until_refresh_cache() {
    let mut pool = TextPool::new();
    // 192 distinct keys take the 192 cells.
    let key = |code: u32| code | 0x1_0000;
    for code in 0..CELL_COUNT as u32 {
        assert_eq!(
            pool.put_glyph(TALK_TEXT_ID, key(code)),
            GlyphCell::Uploaded(code as usize)
        );
    }
    let extra = key(0x200);
    assert_eq!(pool.put_glyph(TALK_TEXT_ID, extra), GlyphCell::Dropped);
    // The same glyph for the same id is found again.
    assert_eq!(pool.put_glyph(TALK_TEXT_ID, key(0)), GlyphCell::Cached(0));
    // Another id shares the cell in a free id position, up to five.
    for id in 2..=5 {
        assert_eq!(pool.put_glyph(id, key(0)), GlyphCell::Cached(0));
    }
    assert_eq!(pool.put_glyph(6, key(0)), GlyphCell::Dropped);

    // `clear_text_cache(1)`: cells with only id 1 go stale but stay taken until
    // `refresh_cache`.
    pool.clear_text_cache(i32::from(TALK_TEXT_ID));
    assert_eq!(pool.put_glyph(TALK_TEXT_ID, extra), GlyphCell::Dropped);
    assert_eq!(pool.held_cells(), 1);
    pool.refresh_cache();
    assert_eq!(pool.uploads(), 1);
    assert_eq!(pool.put_glyph(TALK_TEXT_ID, extra), GlyphCell::Uploaded(1));
}

#[test]
fn a_stale_cell_is_revived_by_its_glyph_before_refresh() {
    let mut pool = TextPool::new();
    let key = glyph_key(0x0A20, 2);
    assert_eq!(pool.put_glyph(1, key), GlyphCell::Uploaded(0));
    pool.clear_text_cache(1);
    assert_eq!(
        pool.cell(0),
        Some(0xFFFF_FFFF_FF00_0000 | CELL_STALE | u64::from(key))
    );
    // The 0xFF position matches, bit 23 is cleared.
    assert_eq!(pool.put_glyph(1, key), GlyphCell::Cached(0));
    pool.refresh_cache();
    assert_eq!(pool.held_cells(), 1);

    // `clear_text_cache(-1)`: every cell 0x0080_0000, which is not free until
    // `refresh_cache`.
    pool.clear_text_cache(-1);
    assert_eq!(pool.cell(5), Some(CELL_STALE));
    pool.refresh_cache();
    assert_eq!(pool.cell(5), Some(CELL_FREE));
    assert_eq!(pool.uploads(), 0);
}

#[test]
fn a_speed_zero_message_looks_up_every_glyph_cell_inside_text_out() -> std::io::Result<()> {
    use crate::message::MessagePacket;
    use crate::message::layout::{FixedPitch, PageStyle, glyph_box};
    let mut raw = Vec::new();
    raw.extend_from_slice(&1_u32.to_le_bytes());
    raw.extend_from_slice(&0_u32.to_le_bytes());
    for word in [0x0060_u16, 0x0061, 0x0062, 0] {
        raw.extend_from_slice(&word.to_le_bytes());
    }
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let style = PageStyle::default();
    let page = packet.simple_page_with_style([0, 0], style, &FixedPitch);
    let mut pool = TextPool::new();
    // Another text holds 191 of the 192 cells.
    for code in 0..CELL_COUNT as u32 - 1 {
        assert!(matches!(
            pool.put_glyph(9, 0x3000 + code),
            GlyphCell::Uploaded(_)
        ));
    }
    // `text_out` with speed 0 runs the text to the end at once: the first glyph
    // takes the last cell, the other two find none.
    assert!(pool.text_out(MESSAGE_BOX_TEXT_ID) > 0);
    let dropped = pool.page_glyph_cells(MESSAGE_BOX_TEXT_ID, &page);
    assert_eq!(dropped.iter().copied().collect::<Vec<_>>(), [1, 2]);
    let laid = packet.simple_page_dropping([0, 0], style, &FixedPitch, &dropped);
    // No sprite for them, and the pen moved one glyph box each.
    assert_eq!(laid.revealed_glyphs(usize::MAX).count(), 1);
    let x = |index| laid.placed(index).expect("laid").x;
    assert_eq!(x(2) - x(1), glyph_box(style.dimensions)[0]);
    // Deleting clears by id and clears the text cache: that frees the slot and
    // leaves the cell stale until `refresh_cache`.
    pool.apply(TextPoolOp::ClearById(i32::from(MESSAGE_BOX_TEXT_ID)));
    pool.apply(TextPoolOp::ClearTextCache(i32::from(MESSAGE_BOX_TEXT_ID)));
    assert_eq!(pool.live_slots(), 0);
    assert_eq!(pool.held_cells(), CELL_COUNT - 1);
    pool.refresh_cache();
    assert_eq!(pool.uploads(), (CELL_COUNT - 1) as u16);
    Ok(())
}

#[test]
fn glyph_key_packs_code_and_page() {
    // low - 0x10 + (high & 0x3F) * 0xF0 | (high & 0xC0) << 8 | page << 16.
    assert_eq!(glyph_key(0x0010, 0), 0);
    assert_eq!(glyph_key(0x0160, 1), 0x50 + 0xF0 | 0x1_0000);
    assert_eq!(glyph_key(0xC1FF, 2), (0xEF + 0xF0) | 0xC000 | 0x2_0000);
}

/// The name-plate text on the pool: the plate's id (record byte 0xD) takes a
/// slot; each name glyph looks for a cell and one with none is dropped; a
/// simple plate with no slot is cleared; id 0 does nothing.
#[test]
fn a_name_plate_takes_a_slot_and_cells_for_its_name() {
    use crate::message::window::NameDispParam;
    let mut pool = TextPool::new();
    let mut name = [0u16; 16];
    name[..2].copy_from_slice(&[0x0120, 0x0121]);
    let param = NameDispParam {
        character: 3,
        name: Some(name),
        ..NameDispParam::default()
    };
    assert_eq!(
        pool.name_plate_text(0, &param, None),
        NamePlateText::default()
    );
    let text = pool.name_plate_text(0xD, &param, None);
    assert_eq!((text.slot, text.dropped, text.cleared), (1, 0, false));
    // With every cell held by other glyphs, both name glyphs are dropped.
    let mut pool = TextPool::new();
    for word in 0..CELL_COUNT as u16 {
        pool.put_glyph(2, glyph_key(0x0310 + word, 1));
    }
    let text = pool.name_plate_text(0xE, &param, None);
    assert_eq!((text.slot, text.dropped), (1, 0b11));
    // A simple plate that finds no slot is cleared.
    let mut pool = TextPool::new();
    for _ in 1..SLOT_LIMIT {
        pool.text_out(1);
    }
    let simple = NameDispParam {
        simple: true,
        ..NameDispParam::default()
    };
    assert!(pool.name_plate_text(0xD, &simple, None).cleared);
}
