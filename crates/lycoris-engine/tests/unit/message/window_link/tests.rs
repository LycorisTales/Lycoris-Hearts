use super::*;

fn flags() -> EventFlags {
    EventFlags::from_words([0; 256])
}

/// A fresh press is in both the new-press and the repeat word; party of four.
fn press(link: &mut LinkState, flags: &mut EventFlags, word: u16) {
    link.run_input(word, word, 4, flags).unwrap();
}

#[test]
fn list_projection_uses_source_bitfields_and_unlocks() {
    let mut flags = flags();
    for (slot, id) in [0u32, 2, 15, 11, 2, 14, 1, 0, 3, 10]
        .into_iter()
        .enumerate()
    {
        write_bits(&mut flags, LIST_FIRST_FLAG + slot as u32 * 4, 4, id);
    }
    flags.set(UNLOCK_FIRST_FLAG + 2, true);
    flags.set(UNLOCK_FIRST_FLAG + 11, true);
    flags.set(UNLOCK_FIRST_FLAG + 14, true);
    assert_eq!(LinkState::available_ids(&flags), [0, 2, 11, 2, 14, 0]);
    flags.set(UNLOCK_FIRST_FLAG + 1, true);
    assert_eq!(LinkState::available_ids(&flags), [0, 2, 11, 2, 14, 1, 0]);
}

#[test]
fn rank_swap_commit_persists_four_noncontiguous_bitfields() {
    let mut flags = flags();
    write_bits(&mut flags, LIST_FIRST_FLAG, 4, 1);
    flags.set(UNLOCK_FIRST_FLAG + 1, true);
    for (start, rank) in RANK_FLAG_STARTS[0].into_iter().zip([0, 1, 2, 7]) {
        write_bits(&mut flags, u32::from(start), 3, rank);
    }
    let mut link = LinkState::new();
    press(&mut link, &mut flags, CROSS); // list
    assert_eq!(link.list_rows, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    press(&mut link, &mut flags, CROSS); // list child closes
    assert_eq!(link.stage, LinkStage::ListResult);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(0));
    assert!(link.advance_parent(&mut flags)); // Navi Work creates rank
    assert_eq!(link.ranks, [0, 1, 2, -1]);
    assert_eq!(link.rank_cursor, 4, "native rank Init selects userdata 5");
    // SetCursorPoints 3F86B0: userdata 1..3 then 5, and neither end wraps.
    press(&mut link, &mut flags, DOWN);
    assert_eq!(link.rank_cursor, 4);
    for row in [2, 1, 0, 0] {
        press(&mut link, &mut flags, UP);
        assert_eq!(link.rank_cursor, row);
    }
    press(&mut link, &mut flags, CROSS); // select userdata 1
    assert_eq!(link.selected_rank, Some(0));
    press(&mut link, &mut flags, DOWN);
    press(&mut link, &mut flags, CROSS); // SwapChrIndex(1, 2) swaps by value
    assert_eq!(link.ranks, [0, 2, 1, -1]);
    press(&mut link, &mut flags, CROSS); // select userdata 2
    press(&mut link, &mut flags, DOWN);
    press(&mut link, &mut flags, DOWN); // confirm is no point while selected
    assert_eq!(link.rank_cursor, 2);
    press(&mut link, &mut flags, CROSS); // nobody holds rank 3: no swap
    assert_eq!(link.ranks, [0, 2, 1, -1]);
    assert_eq!(link.selected_rank, None);
    press(&mut link, &mut flags, DOWN); // confirm userdata 5
    assert_eq!(link.rank_cursor, 4);
    press(&mut link, &mut flags, CROSS);
    assert_eq!(link.stage, LinkStage::RankResult);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(0));
    assert!(link.advance_parent(&mut flags));
    assert_eq!(link.stage, LinkStage::Navi);
    assert_eq!(LinkState::slot_id(&flags, 0), Some(1));
    assert_eq!(read_ranks(&flags, 1), [0, 2, 1, -1]);
    assert_eq!(read_bits(&flags, 861, 3), 7);
}

// CCampCursor::Run 31F368..31F55C moves the Link cursor from the repeat word
// (Radi+0x54C), so a repeat pulse with no new press still moves it.
#[test]
fn cursor_moves_on_the_repeat_word() {
    let mut flags = flags();
    let mut link = LinkState::new();
    // Navi 3F9B28..3F9BC0: slot 1 has no Up link, so Up|Right takes Right.
    link.run_input(0, UP, 4, &mut flags).unwrap();
    assert_eq!(link.slot, 1);
    link.run_input(0, UP | RIGHT, 4, &mut flags).unwrap();
    assert_eq!(link.slot, 2);
    press(&mut link, &mut flags, CROSS);
    assert_eq!(link.stage, LinkStage::List);
    assert_eq!((link.list_rows.len(), link.list_cursor), (10, 0));
    link.run_input(0, DOWN, 4, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 1);
    // List 3F8F40..3F8F78: the rows and Return are one ring.
    link.run_input(0, UP, 4, &mut flags).unwrap();
    link.run_input(0, UP, 4, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 10);
    link.run_input(0, DOWN, 4, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 0);
    // The new-press word alone does not move the cursor.
    link.run_input(DOWN, 0, 4, &mut flags).unwrap();
    assert_eq!(link.list_cursor, 0);
}
